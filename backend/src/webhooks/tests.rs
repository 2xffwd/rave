use std::sync::atomic::{AtomicU16, Ordering};

use axum::body::Bytes;
use axum::http::HeaderMap;

use super::*;

const USER: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn signature_is_hmac_of_timestamp_dot_body() {
    // Fixed vector: HMAC-SHA256("whsec_test", "1700000000.{\"a\":1}").
    let sig = sign("whsec_test", 1_700_000_000, br#"{"a":1}"#);
    assert!(sig.starts_with("sha256="));
    assert_eq!(sig.len(), 7 + 64);
    assert_eq!(sig, sign("whsec_test", 1_700_000_000, br#"{"a":1}"#), "deterministic");
    assert_ne!(sig, sign("whsec_test", 1_700_000_001, br#"{"a":1}"#), "timestamp is signed");
    assert_ne!(sig, sign("whsec_other", 1_700_000_000, br#"{"a":1}"#));
    // Same as a plain HMAC over the joined string.
    let mut mac = SimpleHmac::<Sha256>::new_from_slice(b"whsec_test").unwrap();
    mac.update(br#"1700000000.{"a":1}"#);
    let hex: String = mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(sig, format!("sha256={hex}"));
}

#[test]
fn secrets_and_ids_have_their_shape() {
    let s = new_secret();
    assert!(s.starts_with("whsec_") && s.len() == 6 + 43, "{s}");
    assert_ne!(s, new_secret());
    let id = new_hook_id();
    assert!(id.starts_with("wh_") && id.len() == 13 && id[3..].bytes().all(|b| b.is_ascii_alphanumeric()));
    assert_eq!(new_event_id().len(), 32);
}

#[test]
fn backoff_schedule_and_jitter() {
    for (i, base) in BACKOFF_SECS.iter().enumerate() {
        for _ in 0..20 {
            let d = backoff(i as i64 + 1).unwrap();
            assert!((d as f64) >= (*base as f64) * 0.79 && (d as f64) <= (*base as f64) * 1.21, "attempt {}: {d}", i + 1);
        }
    }
    assert_eq!(backoff(BACKOFF_SECS.len() as i64 + 1), None, "gives up after the last");
    assert_eq!(backoff(0), None);
}

#[test]
fn outcomes() {
    assert_eq!(outcome_of(200, None), Outcome::Delivered);
    assert_eq!(outcome_of(204, None), Outcome::Delivered);
    assert_eq!(outcome_of(410, None), Outcome::Gone);
    assert_eq!(outcome_of(429, Some(99_999)), Outcome::Retry(Some(MAX_RETRY_AFTER_SECS)));
    assert_eq!(outcome_of(503, Some(20)), Outcome::Retry(Some(20)));
    assert_eq!(outcome_of(500, Some(20)), Outcome::Retry(None));
    assert_eq!(outcome_of(408, None), Outcome::Retry(None));
    assert_eq!(outcome_of(404, None), Outcome::ClientError);
    assert_eq!(outcome_of(302, None), Outcome::ClientError, "redirects are not followed");
}

#[test]
fn disable_rule_needs_a_day_and_ten_failures() {
    let day = DISABLE_AFTER_SECS;
    assert!(!should_disable(9, None, 0, day * 2), "nine failures");
    assert!(!should_disable(50, None, 0, day - 1), "less than a day");
    assert!(should_disable(10, None, 0, day));
    assert!(!should_disable(10, Some(day / 2), 0, day), "success within the day");
}

#[test]
fn event_lists_and_scopes() {
    let (events, scopes) = event_lists(&["chat.message.received".into(), "message.received".into(), "message.received".into()]).unwrap();
    assert_eq!(events, "message.received chat.message.received");
    assert_eq!(scopes, "mail.read chat.read");
    assert!(event_lists(&[]).is_err());
    assert!(event_lists(&["webhook.test".into()]).is_err(), "the test event is not picked");
}

#[test]
fn chat_filters() {
    let base = ChatMeta { account: "main".into(), ..Default::default() };
    let notify = HookOptions::default();
    let dm = HookOptions { chat_filter: ChatFilter::DirectOrMention, ..Default::default() };
    let all = HookOptions { chat_filter: ChatFilter::All, ..Default::default() };
    assert!(!base.passes(&notify));
    assert!(ChatMeta { notify: true, ..base.clone() }.passes(&notify));
    assert!(!base.passes(&dm));
    assert!(ChatMeta { direct: true, ..base.clone() }.passes(&dm));
    assert!(ChatMeta { mention: true, ..base.clone() }.passes(&dm));
    assert!(ChatMeta { reply_to_own: true, ..base.clone() }.passes(&dm));
    assert!(base.passes(&all));
    let main_only = HookOptions { chat_filter: ChatFilter::All, chat_accounts: vec!["main".into()], ..HookOptions::default() };
    assert!(!ChatMeta { account: "external".into(), ..base.clone() }.passes(&main_only));
    // Widening.
    assert!(notify.widened_by(&all));
    assert!(!all.widened_by(&notify));
    assert!(main_only.widened_by(&HookOptions { chat_filter: ChatFilter::Notify, chat_accounts: vec!["main".into(), "external".into()], ..HookOptions::default() }));
    assert!(HookOptions { chat_filter: ChatFilter::Notify, chat_accounts: vec!["x".into()], ..HookOptions::default() }.normalized().is_err());
    assert_eq!(HookOptions::parse("not json"), HookOptions::default());
}

#[test]
fn payloads_carry_no_content() {
    let m = MailMeta {
        folder: "INBOX".into(),
        uid: 42,
        uid_validity: 7,
        message_id: Some("<a@example.com>".into()),
        subject: "s".repeat(400),
        from_name: "Sam Example".into(),
        from_address: "sam@example.com".into(),
        date_epoch: 1_800_000_000,
        size: 100,
        has_attachments: true,
        account: None,
        arrived: Some(1_800_000_001),
    };
    let v = mail_payload("e1", 1_800_000_003, "alex@example.com", "wh_x", &m);
    assert_eq!(v["event"], EVENT_MAIL);
    assert_eq!(v["sent_at"], "2027-01-15T08:00:03Z");
    assert_eq!(v["folder"], "INBOX");
    assert_eq!(v["uid"], 42);
    assert_eq!(v["subject"].as_str().unwrap().chars().count(), 300);
    for key in ["body", "snippet", "text"] {
        assert!(v.get(key).is_none());
    }
    let c = chat_payload("e2", 0, "alex@example.com", "wh_x", &ChatMeta { account: "main".into(), ..Default::default() });
    for key in ["body", "formatted", "filename"] {
        assert!(c.get(key).is_none());
    }
}

fn policy(raw: &str) -> PrivateHosts {
    PrivateHosts::parse_for(raw, "WEBHOOK_ALLOWED_PRIVATE_HOSTS").unwrap()
}

#[test]
fn url_policy() {
    let public = WebhookHttp::new(policy("")).unwrap();
    assert!(public.check_url("https://hooks.example.com/x?k=1").is_ok());
    assert!(public.check_url("http://hooks.example.com/x").is_err(), "plain http to a public host");
    assert!(public.check_url("https://127.0.0.1/x").is_err(), "loopback");
    assert!(public.check_url("https://192.168.1.5/x").is_err(), "private");
    assert!(public.check_url("https://169.254.169.254/latest").is_err(), "metadata");
    assert!(public.check_url("https://user:pw@hooks.example.com/").is_err(), "credentials");
    assert!(public.check_url("ftp://hooks.example.com/").is_err());
    assert!(public.check_url("webcal://hooks.example.com/").is_err(), "only http(s)");
    assert!(public.check_url(&format!("https://hooks.example.com/{}", "a".repeat(MAX_URL_LEN))).is_err());
    let lan = WebhookHttp::new(policy("192.168.1.0/24, ha.home.example:8123")).unwrap();
    assert!(lan.check_url("http://192.168.1.5:8123/api/webhook/abc").is_ok(), "listed range, http");
    assert!(lan.check_url("http://ha.home.example:8123/api/webhook/abc").is_ok(), "listed name and port");
    assert!(lan.check_url("http://ha.home.example:9999/").is_err(), "other port");
    assert!(lan.check_url("https://10.0.0.1/").is_err(), "not listed");
    assert!(WebhookHttp::new(policy("0.0.0.0/0")).unwrap().check_url("https://169.254.169.254/").is_err(), "metadata stays refused");
    assert!(PrivateHosts::parse_for("not a host!", "WEBHOOK_ALLOWED_PRIVATE_HOSTS").unwrap_err().starts_with("WEBHOOK_ALLOWED_PRIVATE_HOSTS"));
}

#[test]
fn display_url_hides_path_and_query() {
    let u = url::Url::parse("https://hooks.example.com:8443/api/webhook/SECRET?x=1").unwrap();
    assert_eq!(url_display(&u), "https://hooks.example.com:8443");
    let u = url::Url::parse("http://[fd00::1]/x").unwrap();
    assert_eq!(url_display(&u), "http://[fd00::1]");
}

// --- Delivery against a local receiver --------------------------------------

#[derive(Clone)]
struct Receiver {
    got: Arc<Mutex<Vec<(HeaderMap, Bytes)>>>,
    status: Arc<AtomicU16>,
}

async fn receiver() -> (String, Receiver) {
    let r = Receiver { got: Arc::new(Mutex::new(Vec::new())), status: Arc::new(AtomicU16::new(200)) };
    let state = r.clone();
    let app = axum::Router::new().route(
        "/hook",
        axum::routing::post(move |headers: HeaderMap, body: Bytes| {
            let state = state.clone();
            async move {
                state.got.lock().unwrap().push((headers, body));
                let status = state.status.load(Ordering::SeqCst);
                let mut resp = axum::response::Response::new(axum::body::Body::from("ok"));
                *resp.status_mut() = axum::http::StatusCode::from_u16(status).unwrap();
                if status == 302 {
                    resp.headers_mut().insert("location", "http://127.0.0.1:1/elsewhere".parse().unwrap());
                }
                resp
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/hook"), r)
}

struct Env {
    _tmp: tempfile::TempDir,
    svc: Arc<Webhooks>,
    server_db: Arc<db::server::ServerDb>,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_str().unwrap().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let pool = Arc::new(db::pool::DbPoolManager::new(dir.clone(), 2, Duration::from_secs(600), 10));
    let server_db = Arc::new(db::server::ServerDb::open(&dir).unwrap());
    let http = WebhookHttp::new(policy("127.0.0.1/32")).unwrap();
    let svc = Arc::new(Webhooks::new(http, &[7u8; 32], pool, Arc::clone(&server_db)));
    Env { _tmp: tmp, svc, server_db }
}

async fn add_hook(svc: &Webhooks, url: &str, secret: &str, token_id: Option<&str>) -> String {
    let id = new_hook_id();
    let h = db::webhooks::Hook {
        id: id.clone(),
        name: "Home".into(),
        url_sealed: svc.seal_url(USER, &id, url),
        url_display: "http://127.0.0.1".into(),
        secret_sealed: svc.seal_secret(USER, &id, secret),
        prev_secret_sealed: None,
        prev_secret_until: None,
        scopes: "mail.read".into(),
        events: EVENT_MAIL.into(),
        options: "{}".into(),
        token_id: token_id.map(str::to_string),
        enabled: true,
        disabled_reason: None,
        fail_streak: 0,
        first_fail_at: None,
        last_success_at: None,
        last_error: None,
        last_attempt_at: None,
        created_at: now(),
        updated_at: now(),
    };
    db::pool::with_user_db(&svc.pool, USER, move |c| db::webhooks::insert(c, &h, MAX_PER_USER)).await.unwrap();
    svc.changed(USER);
    id
}

fn mail(uid: u32) -> MailMeta {
    MailMeta {
        folder: "INBOX".into(),
        uid,
        uid_validity: 1,
        message_id: None,
        subject: "Invoice".into(),
        from_name: "Example Shop".into(),
        from_address: "billing@shop.example.net".into(),
        date_epoch: 1_800_000_000,
        size: 10,
        has_attachments: false,
        account: None,
        arrived: None,
    }
}

async fn heads(svc: &Webhooks) -> Vec<db::webhooks::QueuedEvent> {
    db::pool::with_user_db(&svc.pool, USER, |c| db::webhooks::heads(c, now())).await.unwrap()
}

async fn hook(svc: &Webhooks, id: &str) -> db::webhooks::Hook {
    let id = id.to_string();
    db::pool::with_user_db(&svc.pool, USER, move |c| db::webhooks::get(c, &id)).await.unwrap().unwrap()
}

#[tokio::test]
async fn delivers_signed_event_once() {
    let e = env();
    let (url, rx) = receiver().await;
    let id = add_hook(&e.svc, &url, "whsec_abc", None).await;
    e.svc.mail_received(USER, "alex@example.com", vec![mail(5)], false).await;
    e.svc.mail_received(USER, "alex@example.com", vec![mail(5)], false).await;
    let q = heads(&e.svc).await;
    assert_eq!(q.len(), 1);
    e.svc.deliver(USER, q[0].clone()).await;
    assert!(heads(&e.svc).await.is_empty(), "delivered, and the second raise was a duplicate");

    let got = rx.got.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    let (headers, body) = &got[0];
    let ts: i64 = headers["x-rave-timestamp"].to_str().unwrap().parse().unwrap();
    assert!((now() - ts).abs() < 60);
    assert_eq!(headers["x-rave-signature"].to_str().unwrap(), sign("whsec_abc", ts, body));
    assert_eq!(headers["x-rave-event"], EVENT_MAIL);
    assert_eq!(headers["x-rave-attempt"], "1");
    assert!(headers.get("x-rave-signature-previous").is_none());
    let v: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(v["uid"], 5);
    assert_eq!(v["hook"], id.as_str());
    assert_eq!(v["login"], "alex@example.com");

    let h = hook(&e.svc, &id).await;
    assert!(h.last_success_at.is_some() && h.fail_streak == 0);
    let log = db::pool::with_user_db(&e.svc.pool, USER, move |c| db::webhooks::attempts(c, &h.id, 10)).await.unwrap();
    assert_eq!(log[0].status, Some(200));
}

#[tokio::test]
async fn server_error_is_retried_later_with_the_same_body() {
    let e = env();
    let (url, rx) = receiver().await;
    rx.status.store(500, Ordering::SeqCst);
    let id = add_hook(&e.svc, &url, "whsec_abc", None).await;
    e.svc.mail_received(USER, "alex@example.com", vec![mail(6)], false).await;
    let first = heads(&e.svc).await.remove(0);
    e.svc.deliver(USER, first.clone()).await;
    let again = heads(&e.svc).await.remove(0);
    assert_eq!(again.attempts, 1);
    assert!(again.next_attempt_at >= now() + 20, "backoff");
    assert_eq!(again.body, first.body);
    let h = hook(&e.svc, &id).await;
    assert_eq!((h.fail_streak, h.enabled), (1, true));
    assert_eq!(h.last_error.as_deref(), Some("HTTP 500"));

    rx.status.store(200, Ordering::SeqCst);
    e.svc.deliver(USER, again).await;
    let got = rx.got.lock().unwrap().clone();
    assert_eq!(got.len(), 2);
    assert_eq!(got[1].0["x-rave-attempt"], "2");
    assert_eq!(got[0].0["x-rave-delivery"], got[1].0["x-rave-delivery"], "same delivery id across retries");
    assert_eq!(got[0].1, got[1].1, "byte-identical body");
    assert_eq!(hook(&e.svc, &id).await.fail_streak, 0);
}

#[tokio::test]
async fn gone_turns_the_hook_off() {
    let e = env();
    let (url, rx) = receiver().await;
    rx.status.store(410, Ordering::SeqCst);
    let id = add_hook(&e.svc, &url, "whsec_abc", None).await;
    e.svc.mail_received(USER, "alex@example.com", vec![mail(7), mail(8)], false).await;
    let q = heads(&e.svc).await.remove(0);
    e.svc.deliver(USER, q).await;
    let h = hook(&e.svc, &id).await;
    assert!(!h.enabled);
    assert_eq!(h.disabled_reason.as_deref(), Some(reasons::GONE));
    assert!(heads(&e.svc).await.is_empty(), "a disabled hook's queue waits");
    assert!(!e.svc.wants_mail(USER).await);
}

#[tokio::test]
async fn redirect_is_not_followed_and_client_errors_give_up() {
    let e = env();
    let (url, rx) = receiver().await;
    rx.status.store(302, Ordering::SeqCst);
    add_hook(&e.svc, &url, "whsec_abc", None).await;
    e.svc.mail_received(USER, "alex@example.com", vec![mail(9)], false).await;
    for _ in 0..CLIENT_ERROR_ATTEMPTS {
        let q = heads(&e.svc).await.remove(0);
        e.svc.deliver(USER, q).await;
    }
    assert!(heads(&e.svc).await.is_empty(), "given up after {CLIENT_ERROR_ATTEMPTS} attempts");
    assert_eq!(rx.got.lock().unwrap().len() as i64, CLIENT_ERROR_ATTEMPTS, "the redirect target was never asked");
}

#[tokio::test]
async fn refused_host_never_gets_a_request() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_str().unwrap().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let pool = Arc::new(db::pool::DbPoolManager::new(dir.clone(), 2, Duration::from_secs(600), 10));
    let server_db = Arc::new(db::server::ServerDb::open(&dir).unwrap());
    // No private hosts allowed: a URL stored before the setting changed is refused at send time.
    let svc = Arc::new(Webhooks::new(WebhookHttp::new(policy("")).unwrap(), &[7u8; 32], pool, server_db));
    let (url, rx) = receiver().await;
    let id = add_hook(&svc, &url, "whsec_abc", None).await;
    svc.mail_received(USER, "alex@example.com", vec![mail(10)], false).await;
    let q = heads(&svc).await.remove(0);
    svc.deliver(USER, q).await;
    assert!(rx.got.lock().unwrap().is_empty());
    assert_eq!(hook(&svc, &id).await.last_error.as_deref(), Some("refused_host"));
}

#[tokio::test]
async fn test_send_is_rate_limited_and_logged() {
    let e = env();
    let (url, rx) = receiver().await;
    let id = add_hook(&e.svc, &url, "whsec_abc", None).await;
    let sent = e.svc.send_test(USER, "alex@example.com", &id).await.unwrap();
    assert_eq!(sent.status, Some(200));
    assert_eq!(e.svc.send_test(USER, "alex@example.com", &id).await.unwrap_err(), "rate_limited");
    let got = rx.got.lock().unwrap().clone();
    assert_eq!(got[0].0["x-rave-event"], EVENT_TEST);
    let hid = id.clone();
    let log = db::pool::with_user_db(&e.svc.pool, USER, move |c| db::webhooks::attempts(c, &hid, 10)).await.unwrap();
    assert_eq!(log[0].event_type, EVENT_TEST);
}

#[tokio::test]
async fn previous_secret_signs_during_the_grace() {
    let e = env();
    let (url, rx) = receiver().await;
    let id = add_hook(&e.svc, &url, "whsec_new", None).await;
    let mut h = hook(&e.svc, &id).await;
    h.prev_secret_sealed = Some(e.svc.seal_secret(USER, &id, "whsec_old"));
    h.prev_secret_until = Some(now() + 60);
    db::pool::with_user_db(&e.svc.pool, USER, move |c| db::webhooks::save(c, &h)).await.unwrap();
    e.svc.send_test(USER, "alex@example.com", &id).await.unwrap();
    let (headers, body) = rx.got.lock().unwrap()[0].clone();
    let ts: i64 = headers["x-rave-timestamp"].to_str().unwrap().parse().unwrap();
    assert_eq!(headers["x-rave-signature"].to_str().unwrap(), sign("whsec_new", ts, &body));
    assert_eq!(headers["x-rave-signature-previous"].to_str().unwrap(), sign("whsec_old", ts, &body));
}

#[tokio::test]
async fn revoked_token_turns_the_hook_off() {
    let e = env();
    let (url, rx) = receiver().await;
    let id = add_hook(&e.svc, &url, "whsec_abc", Some("tok_gone")).await;
    let _ = &e.server_db;
    e.svc.mail_received(USER, "alex@example.com", vec![mail(11)], false).await;
    let q = heads(&e.svc).await.remove(0);
    e.svc.deliver(USER, q).await;
    assert!(rx.got.lock().unwrap().is_empty());
    assert_eq!(hook(&e.svc, &id).await.disabled_reason.as_deref(), Some(reasons::TOKEN_REVOKED));
}

#[tokio::test]
async fn bursts_are_not_announced() {
    let e = env();
    let (url, _rx) = receiver().await;
    let id = add_hook(&e.svc, &url, "whsec_abc", None).await;
    e.svc.mail_received(USER, "alex@example.com", (1000..=(1000 + MAX_BURST as u32)).map(mail).collect(), false).await;
    assert!(heads(&e.svc).await.is_empty());
    let log = db::pool::with_user_db(&e.svc.pool, USER, move |c| db::webhooks::attempts(c, &id, 10)).await.unwrap();
    assert_eq!(log[0].error.as_deref(), Some(&*format!("burst:{}", MAX_BURST + 1)));
}

#[tokio::test]
async fn password_change_pauses_and_drops_the_queue() {
    let e = env();
    let (url, _rx) = receiver().await;
    let id = add_hook(&e.svc, &url, "whsec_abc", None).await;
    e.svc.mail_received(USER, "alex@example.com", vec![mail(12)], false).await;
    e.svc.pause_all(USER, reasons::PASSWORD_CHANGED).await;
    let h = hook(&e.svc, &id).await;
    assert_eq!((h.enabled, h.disabled_reason.as_deref()), (false, Some(reasons::PASSWORD_CHANGED)));
    let n = db::pool::with_user_db(&e.svc.pool, USER, move |c| db::webhooks::queued_count(c, &id)).await.unwrap();
    assert_eq!(n, 0);
}

fn mail_v(uid: u32, validity: u32) -> MailMeta {
    MailMeta { uid_validity: validity, ..mail(uid) }
}

#[test]
fn only_mail_after_the_baseline_counts() {
    let batch = [mail(40), mail(50), mail(51), mail(60)];
    // Created when the inbox's newest message was UID 50: 51 and 60 only.
    assert_eq!(mail_after_baseline((1, 50), false, &batch), (vec![2, 3], None));
    // Even when the batch is a first load of the folder.
    assert_eq!(mail_after_baseline((1, 50), true, &batch), (vec![2, 3], None));
}

#[test]
fn a_first_load_with_an_unknown_baseline_sets_it_and_gives_nothing() {
    let batch = [mail(1), mail(2), mail(3)];
    assert_eq!(mail_after_baseline((0, 0), true, &batch), (vec![], Some((1, 3))));
    // Not a first load: what is new counts, and the baseline becomes known.
    assert_eq!(mail_after_baseline((0, 0), false, &[mail(4)]), (vec![0], Some((1, 4))));
}

#[test]
fn a_rebuilt_inbox_is_a_new_baseline() {
    let batch = [mail_v(1, 9), mail_v(2, 9)];
    assert_eq!(mail_after_baseline((1, 50), false, &batch), (vec![], Some((9, 2))));
    assert_eq!(mail_after_baseline((1, 50), false, &[]), (vec![], None));
}

#[tokio::test]
async fn hooks_never_fire_for_mail_from_before_they_were_made() {
    let e = env();
    let (url, _rx) = receiver().await;
    let id = add_hook(&e.svc, &url, "whsec_abc", None).await;
    let hid = id.clone();
    db::pool::with_user_db(&e.svc.pool, USER, move |c| db::webhooks::set_mail_baseline(c, &hid, (1, 50))).await.unwrap();
    // Old mail the sync only now brings into the cache (a first open, a gap fill).
    e.svc.mail_received(USER, "alex@example.com", vec![mail(10), mail(49), mail(50)], true).await;
    assert!(heads(&e.svc).await.is_empty());
    e.svc.mail_received(USER, "alex@example.com", vec![mail(51)], false).await;
    let q = heads(&e.svc).await;
    assert_eq!(q.len(), 1);
    assert!(String::from_utf8_lossy(&q[0].body).contains("\"uid\":51"));
}

#[tokio::test]
async fn an_inbox_first_load_never_announces_its_mail() {
    let e = env();
    let (url, _rx) = receiver().await;
    let id = add_hook(&e.svc, &url, "whsec_abc", None).await;
    e.svc.mail_received(USER, "alex@example.com", (1..=30).map(mail).collect(), true).await;
    assert!(heads(&e.svc).await.is_empty());
    let hid = id.clone();
    let base = db::pool::with_user_db(&e.svc.pool, USER, move |c| db::webhooks::mail_baseline(c, &hid)).await.unwrap();
    assert_eq!(base, (1, 30));
    let log = db::pool::with_user_db(&e.svc.pool, USER, move |c| db::webhooks::attempts(c, &id, 10)).await.unwrap();
    assert!(log.is_empty(), "no burst row either: it was never news");
}
