//! `/api/tasks` through the router: lists, tasks, making a task from a mail
//! and opening the mail again, checks, and synced lists without their
//! services (as in DEMO_MODE).

use super::*;
use serde_json::json;

#[tokio::test]
async fn a_task_made_from_a_mail_opens_it_again() {
    let data_dir = TempDir::new().unwrap();
    let (app, folder_id, browser_id, account_id, token, user_hash) = setup_bulk_test_messages(&data_dir, "INBOX");
    let auth = (browser_id.as_str(), account_id.as_str(), token.as_str());
    {
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        conn.execute("UPDATE messages SET message_id = '<m1@example.com>' WHERE uid = 1", []).unwrap();
    }

    let (status, v) = send_json(app.clone(), "GET", "/api/tasks/lists", None, auth).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let list = v["lists"][0]["id"].as_i64().unwrap();
    assert_eq!(v["lists"][0]["kind"], "local");

    let body = json!({ "list_id": list, "title": "Test 1", "due": "2027-03-01", "due_all_day": true, "mail": { "folder_id": folder_id, "uid": 1 } });
    let (status, t) = send_json(app.clone(), "POST", "/api/tasks", Some(body.to_string()), auth).await;
    assert_eq!(status, StatusCode::CREATED, "{t}");
    assert_eq!(t["mail"], json!({ "folder": "INBOX", "uid": 1, "message_id": "<m1@example.com>" }));
    let id = t["id"].as_str().unwrap().to_string();

    let (status, m) = send_json(app.clone(), "GET", &format!("/api/tasks/{id}/mail"), None, auth).await;
    assert_eq!(status, StatusCode::OK, "{m}");
    assert_eq!((m["folder"].as_str(), m["uid"].as_u64()), (Some("INBOX"), Some(1)));
    assert!(m["folder_id"].as_str().is_some_and(|f| !f.is_empty()), "the folder id for this session");

    // The calendar's range: by due day.
    let (_, v) = send_json(app.clone(), "GET", "/api/tasks?due_from=2027-03-01&due_to=2027-03-31&status=all", None, auth).await;
    assert_eq!(v["tasks"].as_array().unwrap().len(), 1);
    let (_, v) = send_json(app.clone(), "GET", "/api/tasks?due_from=2027-04-01", None, auth).await;
    assert!(v["tasks"].as_array().unwrap().is_empty());

    let (status, t) = send_json(app.clone(), "PATCH", &format!("/api/tasks/{id}"), Some(r#"{"completed":true,"due":null}"#.into()), auth).await;
    assert_eq!(status, StatusCode::OK, "{t}");
    assert_eq!((t["completed"].as_bool(), t["due"].is_null()), (Some(true), true));

    // The mail gone from the cache: said so.
    {
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        conn.execute("DELETE FROM messages WHERE uid = 1", []).unwrap();
    }
    let (status, m) = send_json(app.clone(), "GET", &format!("/api/tasks/{id}/mail"), None, auth).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(m["error"]["code"], "TASK_MAIL_GONE");

    let (status, _) = send_json(app.clone(), "DELETE", &format!("/api/tasks/{id}"), None, auth).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn bad_input_is_refused() {
    let data_dir = TempDir::new().unwrap();
    let (app, _folder_id, browser_id, account_id, token, _user_hash) = setup_bulk_test_messages(&data_dir, "INBOX");
    let auth = (browser_id.as_str(), account_id.as_str(), token.as_str());
    for (method, uri, body) in [
        ("POST", "/api/tasks", json!({ "title": "  " })),
        ("POST", "/api/tasks", json!({ "title": "x", "due": "next week" })),
        ("POST", "/api/tasks", json!({ "title": "x", "priority": 12 })),
        ("POST", "/api/tasks", json!({ "title": "x".repeat(2000) })),
        ("POST", "/api/tasks", json!({ "title": "x", "parent_id": "no-such-task" })),
        ("POST", "/api/tasks/lists", json!({ "name": "", "color": "blue" })),
        ("POST", "/api/tasks/lists", json!({ "name": "Home", "color": "plaid" })),
    ] {
        let (status, v) = send_json(app.clone(), method, uri, Some(body.to_string()), auth).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {body}: {v}");
    }
    let (status, _) = send_json(app.clone(), "GET", "/api/tasks?due_from=2027-13-01", None, auth).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send_json(app.clone(), "PATCH", "/api/tasks/nope", Some("{}".into()), auth).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn synced_lists_are_refused_without_their_services() {
    // As in DEMO_MODE: no CalDAV or Google service.
    let data_dir = TempDir::new().unwrap();
    let (app, _folder_id, browser_id, account_id, token, _user_hash) = setup_bulk_test_messages(&data_dir, "INBOX");
    let auth = (browser_id.as_str(), account_id.as_str(), token.as_str());
    let (status, v) = send_json(app.clone(), "PUT", "/api/calendar/caldav/1/tasks", Some(r#"{"enabled":true}"#.into()), auth).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{v}");
    assert_eq!(v["error"]["code"], "CALDAV_UNAVAILABLE");
    let (status, v) = send_json(app.clone(), "PUT", "/api/tasks/google/1", Some(r#"{"enabled":true}"#.into()), auth).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{v}");
    assert_eq!(v["error"]["code"], "TASKS_UNAVAILABLE");
}

#[tokio::test]
async fn a_list_shown_as_a_board_moves_its_cards() {
    let data_dir = TempDir::new().unwrap();
    let (app, _folder_id, browser_id, account_id, token, _user_hash) = setup_bulk_test_messages(&data_dir, "INBOX");
    let auth = (browser_id.as_str(), account_id.as_str(), token.as_str());
    let (_, v) = send_json(app.clone(), "GET", "/api/tasks/lists", None, auth).await;
    let list = v["lists"][0]["id"].as_i64().unwrap();
    assert_eq!(v["lists"][0]["view"], "list");
    let mut ids = Vec::new();
    for title in ["Alpha", "Beta"] {
        let (_, t) = send_json(app.clone(), "POST", "/api/tasks", Some(json!({ "list_id": list, "title": title }).to_string()), auth).await;
        ids.push(t["id"].as_str().unwrap().to_string());
    }

    let (status, l) = send_json(app.clone(), "PUT", &format!("/api/tasks/lists/{list}"), Some(r#"{"view":"board"}"#.into()), auth).await;
    assert_eq!((status, l["view"].as_str()), (StatusCode::OK, Some("board")), "{l}");
    let (status, b) = send_json(app.clone(), "GET", &format!("/api/tasks/lists/{list}/board"), None, auth).await;
    assert_eq!(status, StatusCode::OK, "{b}");
    assert_eq!(b["default"], true);
    let cols: Vec<&str> = b["columns"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(cols, ["todo", "doing", "done"]);
    assert!(b["cards"].as_array().unwrap().iter().all(|c| c["column"] == "todo"));

    // Beta to In progress, then Alpha above it.
    let (status, b) = send_json(app.clone(), "PUT", &format!("/api/tasks/{}/place", ids[1]), Some(json!({ "column": "doing" }).to_string()), auth).await;
    assert_eq!(status, StatusCode::OK, "{b}");
    let (_, b) = send_json(app.clone(), "PUT", &format!("/api/tasks/{}/place", ids[0]), Some(json!({ "column": "doing", "before": ids[1] }).to_string()), auth).await;
    let doing: Vec<&str> = b["cards"].as_array().unwrap().iter().filter(|c| c["column"] == "doing").map(|c| c["title"].as_str().unwrap()).collect();
    assert_eq!(doing, ["Alpha", "Beta"]);
    // Done ticks the task off; archived cards stay on the list.
    let (_, b) = send_json(app.clone(), "PUT", &format!("/api/tasks/{}/place", ids[0]), Some(json!({ "column": "done" }).to_string()), auth).await;
    let alpha = b["cards"].as_array().unwrap().iter().find(|c| c["id"] == ids[0].as_str()).unwrap().clone();
    assert_eq!((alpha["column"].as_str(), alpha["completed"].as_bool()), (Some("done"), Some(true)));
    let (_, b) = send_json(app.clone(), "PUT", &format!("/api/tasks/{}/place", ids[0]), Some(json!({ "archived": true }).to_string()), auth).await;
    assert!(b["cards"].as_array().unwrap().iter().any(|c| c["id"] == ids[0].as_str() && c["archived"] == true));

    // A column of one's own, and refusals.
    let cols = json!({ "columns": [{ "id": "todo", "name": "", "role": "todo" }, { "name": "Review" }, { "id": "done", "name": "Shipped", "role": "done" }] });
    let (status, b) = send_json(app.clone(), "PUT", &format!("/api/tasks/lists/{list}/board"), Some(cols.to_string()), auth).await;
    assert_eq!(status, StatusCode::OK, "{b}");
    assert_eq!((b["default"].as_bool(), b["columns"][1]["name"].as_str(), b["columns"][2]["name"].as_str()), (Some(false), Some("Review"), Some("Shipped")));
    let review = b["columns"][1]["id"].as_str().unwrap().to_string();
    // Beta was in the removed In progress column: To do now (the first open column of its status).
    let beta = |b: &serde_json::Value| b["cards"].as_array().unwrap().iter().find(|c| c["id"] == ids[1].as_str()).unwrap()["column"].as_str().unwrap().to_string();
    assert_eq!(beta(&b), "todo");
    let (_, b) = send_json(app.clone(), "PUT", &format!("/api/tasks/{}/place", ids[1]), Some(json!({ "column": review }).to_string()), auth).await;
    assert_eq!(beta(&b), review);
    for (uri, body) in [
        (format!("/api/tasks/lists/{list}/board"), json!({ "columns": [] })),
        (format!("/api/tasks/lists/{list}/board"), json!({ "columns": [{ "name": "A", "role": "done" }, { "name": "B", "role": "done" }] })),
        (format!("/api/tasks/lists/{list}/board"), json!({ "columns": [{ "id": "a b", "name": "A" }] })),
        (format!("/api/tasks/lists/{list}/board"), json!({ "columns": [{ "name": "" }] })),
        (format!("/api/tasks/lists/{list}"), json!({ "view": "grid" })),
        (format!("/api/tasks/{}/place", ids[1]), json!({ "column": "nowhere" })),
        (format!("/api/tasks/{}/place", ids[1]), json!({})),
    ] {
        let (status, v) = send_json(app.clone(), "PUT", &uri, Some(body.to_string()), auth).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {body}: {v}");
    }
    let (status, _) = send_json(app.clone(), "GET", "/api/tasks/lists/9999/board", None, auth).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// *Archive done as release…* takes the Done cards of the milestone or of
/// none; a PATCH appends to the notes (#72).
#[tokio::test]
async fn a_release_leaves_other_milestones_in_done_and_notes_are_appended() {
    let data_dir = TempDir::new().unwrap();
    let (app, _folder_id, browser_id, account_id, token, _user_hash) = setup_bulk_test_messages(&data_dir, "INBOX");
    let auth = (browser_id.as_str(), account_id.as_str(), token.as_str());
    let (_, v) = send_json(app.clone(), "GET", "/api/tasks/lists", None, auth).await;
    let list = v["lists"][0]["id"].as_i64().unwrap();
    let ms = json!({ "milestones": [{ "name": "1.0" }, { "name": "2.0" }] });
    let (status, b) = send_json(app.clone(), "PUT", &format!("/api/tasks/lists/{list}/milestones"), Some(ms.to_string()), auth).await;
    assert_eq!(status, StatusCode::OK, "{b}");
    let mut ids = Vec::new();
    for (title, milestone) in [("Plain", None), ("For 1.0", Some("1.0")), ("For 2.0", Some("2.0"))] {
        let (_, t) = send_json(app.clone(), "POST", "/api/tasks", Some(json!({ "list_id": list, "title": title, "milestone": milestone }).to_string()), auth).await;
        let id = t["id"].as_str().unwrap().to_string();
        let (status, t) = send_json(app.clone(), "PATCH", &format!("/api/tasks/{id}"), Some(r#"{"completed":true}"#.into()), auth).await;
        assert_eq!(status, StatusCode::OK, "{t}");
        ids.push(id);
    }
    let (status, v) = send_json(app.clone(), "POST", &format!("/api/tasks/lists/{list}/release"), Some(json!({ "milestone": "1.0" }).to_string()), auth).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["archived"], 2, "{v}");
    let card = |id: &str| v["board"]["cards"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap().clone();
    let m1 = v["board"]["milestones"][0]["id"].clone();
    assert_eq!((card(&ids[0])["archived"].clone(), card(&ids[0])["milestone"].clone()), (json!(true), m1.clone()));
    assert_eq!(card(&ids[1])["archived"], true);
    let other = card(&ids[2]);
    assert_eq!((other["archived"].clone(), other["column"].clone(), other["milestone"].clone()), (json!(false), json!("done"), v["board"]["milestones"][1]["id"].clone()), "another milestone's card stays in Done: {other}");

    // notes_append: on a line of its own, a blank line after notes already there.
    let uri = format!("/api/tasks/{}", ids[2]);
    let (_, t) = send_json(app.clone(), "PATCH", &uri, Some(json!({ "notes_append": "Called Alice" }).to_string()), auth).await;
    assert_eq!(t["notes"], "Called Alice");
    let (_, t) = send_json(app.clone(), "PATCH", &uri, Some(json!({ "notes_append": "Mailed Bob\n" }).to_string()), auth).await;
    assert_eq!(t["notes"], "Called Alice\n\nMailed Bob");
    for bad in [json!({ "notes": "x", "notes_append": "y" }), json!({ "notes_append": "  " }), json!({ "notes_append": "x".repeat(50_000) })] {
        let (status, v) = send_json(app.clone(), "PATCH", &uri, Some(bad.to_string()), auth).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
    }
    let (status, v) = send_json(app.clone(), "POST", "/api/tasks", Some(json!({ "list_id": list, "title": "x", "notes_append": "y" }).to_string()), auth).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
    let (_, t) = send_json(app.clone(), "GET", &format!("/api/tasks?list_id={list}&status=all"), None, auth).await;
    let notes = t["tasks"].as_array().unwrap().iter().find(|x| x["id"] == ids[2].as_str()).unwrap()["notes"].clone();
    assert_eq!(notes, "Called Alice\n\nMailed Bob", "nothing cut or changed by the refusals");
}

/// Sharing a list of Rave's own whose tasks hold what a card cannot: told
/// what would be lost (before any chat server is asked), shared only when
/// the request accepts it.
#[cfg(feature = "matrix")]
#[tokio::test]
async fn sharing_a_list_that_would_lose_subtasks_and_repeats_asks_first() {
    let data_dir = TempDir::new().unwrap();
    let (app, _folder_id, browser_id, account_id, token, user_hash) = setup_bulk_test_messages(&data_dir, "INBOX");
    let auth = (browser_id.as_str(), account_id.as_str(), token.as_str());
    let (status, l) = send_json(app.clone(), "POST", "/api/tasks/lists", Some(json!({ "name": "Garden", "color": "green" }).to_string()), auth).await;
    assert_eq!(status, StatusCode::CREATED, "{l}");
    let list = l["id"].as_i64().unwrap();
    let make = |body: serde_json::Value| {
        let app = app.clone();
        async move {
            let (status, t) = send_json(app, "POST", "/api/tasks", Some(body.to_string()), auth).await;
            assert_eq!(status, StatusCode::CREATED, "{t}");
            t["id"].as_str().unwrap().to_string()
        }
    };
    let parent = make(json!({ "list_id": list, "title": "Plant beds" })).await;
    make(json!({ "list_id": list, "title": "Buy seeds", "parent_id": parent })).await;
    let water = make(json!({ "list_id": list, "title": "Water" })).await;
    {
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        let raw: String = conn.query_row("SELECT raw FROM tasks WHERE id = ?1", [&water], |r| r.get(0)).unwrap();
        conn.execute("UPDATE tasks SET raw = ?2 WHERE id = ?1", rusqlite::params![water, raw.replace("END:VTODO", "RRULE:FREQ=WEEKLY\r\nEND:VTODO")]).unwrap();
    }
    let uri = format!("/api/tasks/lists/{list}/share");
    let (status, v) = send_json(app.clone(), "POST", &uri, Some(json!({ "name": "Garden" }).to_string()), auth).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!((v["error"]["code"].as_str(), v["error"]["detail"].as_str()), (Some("BOARD_SHARE_LOSS"), Some("subtasks:1,repeating:1")), "{v}");
    // Accepted: past the question (no chat here, so refused further on).
    let (_, v) = send_json(app.clone(), "POST", &uri, Some(json!({ "name": "Garden", "accept_loss": true }).to_string()), auth).await;
    assert_ne!(v["error"]["code"], "BOARD_SHARE_LOSS", "{v}");
    let (_, l) = send_json(app.clone(), "GET", "/api/tasks/lists", None, auth).await;
    assert!(l["lists"].as_array().unwrap().iter().any(|x| x["id"] == list && x["kind"] == "local"), "nothing changed: {l}");
}

#[tokio::test]
async fn a_shared_boards_notification_level_is_kept_and_old_clients_still_switch_it() {
    let data_dir = TempDir::new().unwrap();
    let (app, _folder_id, browser_id, account_id, token, user_hash) = setup_bulk_test_messages(&data_dir, "INBOX");
    let auth = (browser_id.as_str(), account_id.as_str(), token.as_str());
    let (board, local) = {
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        conn.execute("INSERT INTO task_lists (kind, remote_id, name) VALUES ('matrix', '!board:example.com', 'Board')", []).unwrap();
        let board = conn.last_insert_rowid();
        conn.execute("INSERT INTO task_lists (kind, name) VALUES ('local', 'Home')", []).unwrap();
        (board, conn.last_insert_rowid())
    };
    let uri = format!("/api/tasks/lists/{board}/notify");
    let (status, v) = send_json(app.clone(), "GET", &uri, None, auth).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v, json!({ "level": "me", "enabled": true }), "only what concerns the user, by default");
    let (status, v) = send_json(app.clone(), "PUT", &uri, Some(json!({ "level": "all" }).to_string()), auth).await;
    assert_eq!((status, v), (StatusCode::OK, json!({ "level": "all", "enabled": true })));
    let (_, v) = send_json(app.clone(), "GET", &uri, None, auth).await;
    assert_eq!(v["level"], "all");
    // As before levels: off, and on is `me`.
    let (_, v) = send_json(app.clone(), "PUT", &uri, Some(json!({ "enabled": false }).to_string()), auth).await;
    assert_eq!(v, json!({ "level": "off", "enabled": false }));
    let (_, v) = send_json(app.clone(), "PUT", &uri, Some(json!({ "enabled": true }).to_string()), auth).await;
    assert_eq!(v["level"], "me");
    for body in [json!({}), json!({ "level": "loud" })] {
        let (status, _) = send_json(app.clone(), "PUT", &uri, Some(body.to_string()), auth).await;
        assert!(status.is_client_error(), "{body}");
    }
    let (status, _) = send_json(app.clone(), "GET", &format!("/api/tasks/lists/{local}/notify"), None, auth).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not a shared board");
}

#[tokio::test]
async fn a_shared_boards_visit_returns_the_last_one_before() {
    let data_dir = TempDir::new().unwrap();
    let (app, _folder_id, browser_id, account_id, token, user_hash) = setup_bulk_test_messages(&data_dir, "INBOX");
    let auth = (browser_id.as_str(), account_id.as_str(), token.as_str());
    let (board, local) = {
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        conn.execute("INSERT INTO task_lists (kind, remote_id, name) VALUES ('matrix', '!board:example.com', 'Board')", []).unwrap();
        let board = conn.last_insert_rowid();
        conn.execute("INSERT INTO board_rooms (list_id, account, room_id, user_id) VALUES (?1, 'main', '!board:example.com', '@alice:example.com')", [board]).unwrap();
        conn.execute("INSERT INTO task_lists (kind, name) VALUES ('local', 'Home')", []).unwrap();
        (board, conn.last_insert_rowid())
    };
    let uri = format!("/api/tasks/lists/{board}/visit");
    let (status, v) = send_json(app.clone(), "POST", &uri, Some("{}".into()), auth).await;
    assert_eq!((status, &v), (StatusCode::OK, &json!({ "previous": null })), "the first visit");
    let (_, v) = send_json(app.clone(), "POST", &uri, Some("{}".into()), auth).await;
    assert!(v["previous"].as_i64().is_some_and(|t| t > 0), "{v}");
    let (status, _) = send_json(app.clone(), "POST", &format!("/api/tasks/lists/{local}/visit"), Some("{}".into()), auth).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not a shared board");
}
