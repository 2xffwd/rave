use super::*;
use crate::imap::client::mock::MockImapClient;

const USER: &str = "ab12cd";

struct Env {
    _tmp: tempfile::TempDir,
    db: Arc<db::pool::DbPoolManager>,
    mock: Arc<MockImapClient>,
}

impl Env {
    fn new(mock: MockImapClient) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
        let db = Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10));
        Env { _tmp: tmp, db, mock: Arc::new(mock) }
    }

    fn ctx(&self) -> JobCtx {
        JobCtx {
            imap: self.mock.clone(),
            creds: ImapCredentials { host: "imap.example.com".into(), port: 993, tls: true, email: "user@example.com".into(), password: "x".into() },
            db: self.db.clone(),
            user_hash: USER.into(),
            events: None,
            search: None,
        }
    }

    async fn sql<T: Send + 'static>(&self, f: impl FnOnce(&Connection) -> Result<T, String> + Send + 'static) -> T {
        db::pool::with_user_db(&self.db, USER, f).await.unwrap()
    }

    /// Create a tag; returns (id, keyword).
    async fn tag(&self, name: &str) -> (String, String) {
        let (id, name) = (format!("tag-{name}"), name.to_string());
        let id2 = id.clone();
        let kw = self.sql(move |c| db::tags::create_tag(c, &id2, &name, "#3b82f6")).await;
        (id, kw)
    }

    async fn job(&self, kind: &str, plan: &JobPlan, total: u32) -> String {
        let plan = serde_json::to_string(plan).unwrap();
        let kind = kind.to_string();
        self.sql(move |c| store::insert_job(c, "job-1", &kind, "Test", &plan, total)).await;
        "job-1".into()
    }

    async fn state(&self) -> store::TagJob {
        self.sql(|c| store::get_job(c, "job-1")).await.unwrap().job
    }
}

fn step(folder: &str, tag_ids: &[&str], estimate: u32) -> ArchiveStep {
    ArchiveStep {
        folder: folder.into(),
        tag_ids: tag_ids.iter().map(|s| s.to_string()).collect(),
        estimate,
        depth: folder.matches('/').count(),
        counted: false,
        done: false,
        kept: false,
    }
}

fn has(flags: &[String], kw: &str) -> bool {
    flags.iter().any(|f| f.eq_ignore_ascii_case(kw))
}

#[tokio::test]
async fn archive_tags_moves_and_deletes_deepest_first() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("Car", 3), ("Car/Service", 2), ("Archive", 1), ("INBOX", 1)]));
    let (car, car_kw) = env.tag("Car").await;
    let (service, service_kw) = env.tag("Service").await;
    let plan = JobPlan::ArchiveFolder {
        archive: "Archive".into(),
        steps: vec![step("Car", &[&car], 3), step("Car/Service", &[&car, &service], 2)],
    };
    let id = env.job(kind::ARCHIVE_FOLDER, &plan, 5).await;
    run(&env.ctx(), &id).await;

    let job = env.state().await;
    assert_eq!((job.state.as_str(), job.done, job.failed, job.total), ("done", 5, 0, 5));
    let boxes = env.mock.mailbox();
    assert!(!boxes.contains_key("Car") && !boxes.contains_key("Car/Service"));
    assert_eq!(*env.mock.deleted_folders.lock().unwrap(), ["Car/Service", "Car"]);
    let archive = &boxes["Archive"];
    assert_eq!(archive.len(), 6);
    let with = |kw: &str| archive.values().filter(|f| has(f, kw)).count();
    assert_eq!((with(&car_kw), with(&service_kw)), (5, 2));
    assert_eq!(boxes["INBOX"].len(), 1, "other folders untouched");
}

#[tokio::test]
async fn large_folders_go_in_batches() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("Old", 1200), ("Archive", 0)]));
    let (old, kw) = env.tag("Old").await;
    let plan = JobPlan::ArchiveFolder { archive: "Archive".into(), steps: vec![step("Old", &[&old], 1000)] };
    let id = env.job(kind::ARCHIVE_FOLDER, &plan, 1000).await;
    run(&env.ctx(), &id).await;

    let stores: Vec<usize> = env.mock.keyword_stores.lock().unwrap().iter().map(|s| s.1.len()).collect();
    assert_eq!(stores, [BATCH, BATCH, 200]);
    let moves: Vec<usize> = env.mock.moves.lock().unwrap().iter().map(|m| m.1.len()).collect();
    assert_eq!(moves, [BATCH, BATCH, 200]);
    let job = env.state().await;
    assert_eq!((job.done, job.total), (1200, 1200), "the estimate is corrected from the server");
    assert!(env.mock.mailbox()["Archive"].values().all(|f| has(f, &kw)));
}

#[tokio::test]
async fn refused_keywords_keep_messages_in_place() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("Car", 4), ("Car/Old", 2), ("Archive", 0)]).with_keywordless_folders(&["Car/Old"]));
    env.mock.fail_store_for(&[2]);
    let (car, _) = env.tag("Car").await;
    let plan = JobPlan::ArchiveFolder {
        archive: "Archive".into(),
        steps: vec![step("Car", &[&car], 4), step("Car/Old", &[&car], 2)],
    };
    let id = env.job(kind::ARCHIVE_FOLDER, &plan, 6).await;
    run(&env.ctx(), &id).await;

    let job = env.state().await;
    assert_eq!((job.state.as_str(), job.done, job.failed), ("done", 3, 3));
    let listed: Vec<(String, Option<u32>)> = job.failures.iter().map(|f| (f.folder.clone(), f.uid)).collect();
    assert_eq!(listed, [("Car".into(), Some(2)), ("Car/Old".into(), Some(1)), ("Car/Old".into(), Some(2))]);
    let boxes = env.mock.mailbox();
    assert_eq!(boxes["Car"].keys().copied().collect::<Vec<_>>(), [2]);
    assert_eq!(boxes["Car/Old"].len(), 2);
    assert_eq!(boxes["Archive"].len(), 3);
    assert!(env.mock.deleted_folders.lock().unwrap().is_empty(), "folders with messages left stay");
}

#[tokio::test]
async fn a_lost_connection_resumes_without_doing_anything_twice() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("Old", 1200), ("Archive", 0)]));
    let (old, _) = env.tag("Old").await;
    let plan = JobPlan::ArchiveFolder { archive: "Archive".into(), steps: vec![step("Old", &[&old], 1200)] };
    let id = env.job(kind::ARCHIVE_FOLDER, &plan, 1200).await;
    env.mock.moves_until_failure(Some(1));
    run(&env.ctx(), &id).await;

    let job = env.state().await;
    assert_eq!((job.state.as_str(), job.done), ("failed", BATCH as u32));
    assert!(job.error.is_some());
    assert_eq!(env.mock.mailbox()["Old"].len(), 700);
    let stores = env.mock.keyword_stores.lock().unwrap().len();

    // Resume: the tags are on already, only the rest moves.
    env.mock.moves_until_failure(None);
    env.sql(|c| store::set_state(c, "job-1", state::RUNNING, None)).await;
    run(&env.ctx(), &id).await;
    let job = env.state().await;
    assert_eq!((job.state.as_str(), job.done, job.failed, job.total), ("done", 1200, 0, 1200));
    assert_eq!(env.mock.keyword_stores.lock().unwrap().len(), stores, "nothing stored twice");
    assert_eq!(env.mock.mailbox()["Archive"].len(), 1200);
    assert!(!env.mock.mailbox().contains_key("Old"));

    // Once more: nothing to do.
    env.sql(|c| store::set_state(c, "job-1", state::RUNNING, None)).await;
    run(&env.ctx(), &id).await;
    assert_eq!(env.mock.moves.lock().unwrap().len(), 3);
    assert_eq!(env.state().await.state, "done");
}

#[tokio::test]
async fn cancel_stops_before_the_next_batch() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("Old", 10), ("Archive", 0)]));
    let (old, _) = env.tag("Old").await;
    let plan = JobPlan::ArchiveFolder { archive: "Archive".into(), steps: vec![step("Old", &[&old], 10)] };
    let id = env.job(kind::ARCHIVE_FOLDER, &plan, 10).await;
    env.sql(|c| store::request_cancel(c, "job-1")).await;
    run(&env.ctx(), &id).await;
    assert_eq!(env.state().await.state, "cancelled");
    assert_eq!(env.mock.mailbox()["Old"].len(), 10);
}

#[tokio::test]
async fn a_missing_archive_folder_fails_the_job() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("Old", 1)]));
    let (old, _) = env.tag("Old").await;
    let plan = JobPlan::ArchiveFolder { archive: "Archive".into(), steps: vec![step("Old", &[&old], 1)] };
    let id = env.job(kind::ARCHIVE_FOLDER, &plan, 1).await;
    run(&env.ctx(), &id).await;
    let job = env.state().await;
    assert_eq!(job.state, "failed");
    assert!(job.error.unwrap().contains("Archive"));
    assert_eq!(env.mock.mailbox()["Old"].len(), 1);
}

#[tokio::test]
async fn merge_moves_every_message_to_the_target_and_deletes_the_source() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("INBOX", 3), ("Archive", 2)]));
    let (work, work_kw) = env.tag("Work").await;
    let (job_tag, job_kw) = env.tag("Job").await;
    let creds = env.ctx().creds;
    env.mock.store_keywords(&creds, "INBOX", &[1, 3], &[job_kw.as_str()], true).await.unwrap();
    env.mock.store_keywords(&creds, "Archive", &[2], &[job_kw.as_str()], true).await.unwrap();
    env.mock.store_keywords(&creds, "INBOX", &[3], &[work_kw.as_str()], true).await.unwrap();
    let plan = JobPlan::Merge { source_id: job_tag.clone(), target_id: work.clone(), folders_done: vec![] };
    let id = env.job(kind::MERGE, &plan, 3).await;
    run(&env.ctx(), &id).await;

    let job = env.state().await;
    assert_eq!((job.state.as_str(), job.done), ("done", 3));
    let boxes = env.mock.mailbox();
    let tagged = |f: &str, kw: &str| boxes[f].iter().filter(|(_, fl)| has(fl, kw)).map(|(u, _)| *u).collect::<Vec<_>>();
    assert_eq!(tagged("INBOX", &work_kw), [1, 3]);
    assert_eq!(tagged("Archive", &work_kw), [2]);
    assert!(tagged("INBOX", &job_kw).is_empty() && tagged("Archive", &job_kw).is_empty());
    let left = env.sql(db::tags::all_tags).await;
    assert_eq!(left.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Work"]);
}

#[tokio::test]
async fn restore_moves_archived_messages_back_into_a_folder() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("Archive", 4)]));
    let (car, kw) = env.tag("Car").await;
    let creds = env.ctx().creds;
    env.mock.store_keywords(&creds, "Archive", &[2, 4], &[kw.as_str()], true).await.unwrap();
    let plan = JobPlan::Restore { tag_id: car, archive: "Archive".into(), folder: "Car".into() };
    let id = env.job(kind::RESTORE, &plan, 0).await;
    run(&env.ctx(), &id).await;

    let job = env.state().await;
    assert_eq!((job.state.as_str(), job.done, job.total), ("done", 2, 2));
    let boxes = env.mock.mailbox();
    assert_eq!(boxes["Car"].len(), 2);
    assert!(boxes["Car"].values().all(|f| has(f, &kw)), "the tag stays");
    assert_eq!(boxes["Archive"].keys().copied().collect::<Vec<_>>(), [1, 3]);
    assert_eq!(*env.mock.created_folders.lock().unwrap(), ["Car"]);
}

#[test]
fn special_folders_cannot_be_archived() {
    for name in ["INBOX", "Sent", "Drafts", "Trash", "Junk", "Spam", "Archive", "Snoozed", "[Gmail]/All Mail", "Papperskorg"] {
        assert!(is_special_folder(name, "", None), "{name}");
    }
    assert!(is_special_folder("Sent Items", "\\Sent", None));
    assert!(is_special_folder("Arkiv", "", Some("Arkiv")));
    assert!(is_special_folder("Saved", "\\HasNoChildren \\Archive", None));
    for name in ["Car", "INBOX/Car", "Projects/Sent ideas", "Receipts"] {
        assert!(!is_special_folder(name, "\\HasNoChildren", Some("Archive")), "{name}");
    }
}

#[test]
fn paths_relative_to_the_archived_folder() {
    assert_eq!(relative_path("Car", "Car", "/"), ["Car"]);
    assert_eq!(relative_path("Car", "Car/Service/2020", "/"), ["Car", "Service", "2020"]);
    assert_eq!(relative_path("INBOX.Projects", "INBOX.Projects.Hus", "."), ["Projects", "Hus"]);
    assert_eq!(relative_path("Resor", "Resor/K&APY-ln", "/"), ["Resor", "Köln"]);
}

#[test]
fn filters_into_archived_folders_are_rewritten() {
    let act = |t: &str, v: Option<&str>| FilterAction { action_type: t.into(), action_value: v.map(Into::into) };
    let targets: HashMap<String, Vec<String>> =
        [("Car/Service".to_string(), vec!["car".to_string(), "service".to_string()])].into_iter().collect();

    let actions = vec![act("mark_read", None), act("tag", Some("car")), act("move", Some("Car/Service"))];
    let out = rewrite_actions(&actions, &targets, "Archive").unwrap();
    let got: Vec<(&str, Option<&str>)> = out.iter().map(|a| (a.action_type.as_str(), a.action_value.as_deref())).collect();
    assert_eq!(got, [("mark_read", None), ("tag", Some("car")), ("tag", Some("service")), ("move", Some("Archive"))]);

    assert!(rewrite_actions(&[act("move", Some("Receipts"))], &targets, "Archive").is_none());

    let folders: HashSet<String> = ["Car".to_string(), "Car/Service".to_string()].into_iter().collect();
    let rule = |actions: Vec<FilterAction>, raw: Option<&str>| FilterRule {
        id: "s1".into(),
        name: "Garage".into(),
        enabled: true,
        priority: 0,
        conditions: vec![],
        match_mode: "all".into(),
        actions,
        stop_processing: false,
        created_at: String::new(),
        updated_at: String::new(),
        raw: raw.map(Into::into),
        agent: false,
        version: None,
    };
    assert_eq!(rule_targets(&rule(actions, None), &folders), ["Car/Service"]);
    assert_eq!(rule_targets(&rule(vec![], Some("if true { fileinto \"Car\"; }")), &folders), ["Car"]);
    assert!(rule_targets(&rule(vec![act("move", Some("Other"))], None), &folders).is_empty());
}
