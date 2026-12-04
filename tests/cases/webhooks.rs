use super::*;
use rusqlite::Connection;
use sha2::{Digest, Sha256};

#[tokio::test]
async fn schema_upgrade() {
    let mut app = App::new();
    let db = Connection::open(&app.path).unwrap();
    let version = |db: &Connection| {
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(version(&db), 3);

    let path = app._temp.path().join("v2.sqlite3");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(include_str!("../../src/schema.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../src/schema_v2.sql"))
        .unwrap();
    let raw = "a".repeat(43);
    db.execute_batch(
        "INSERT INTO workspaces(id,name) VALUES(1,'Studio');
         INSERT INTO users(id,workspace_id,name,handle,password_hash) VALUES(1,1,'Writer','writer','fixture');
         UPDATE workspaces SET owner_id=1;
         INSERT INTO channels(id,workspace_id,name,topic) VALUES(1,1,'news','');
         INSERT INTO messages(id,channel_id,author_id,body,client_id,created_at) VALUES(1,1,1,'original','legacy',1);
         CREATE TABLE webhooks(conflict INTEGER);"
    ).unwrap();
    db.execute(
        "INSERT INTO sessions VALUES(?,1,?)",
        (hex::encode(Sha256::digest(&raw)), i64::MAX),
    )
    .unwrap();
    db.execute(
        "UPDATE messages SET body=?,edited_at=?,original_body_hash=? WHERE id=?",
        ("corrected", 2, Sha256::digest(b"original").as_slice(), 1),
    )
    .unwrap();
    assert!(rill_chat::service(&path, false).is_err());
    assert_eq!(version(&db), 2);
    assert!(db.prepare("SELECT kind FROM users").is_err());
    db.execute("DROP TABLE webhooks", []).unwrap();
    app.service = rill_chat::service(&path, false).unwrap();
    assert_eq!(version(&db), 3);
    let cookie = format!("rill_session={raw}");
    assert_eq!(
        app.get("/state", &cookie).await.body["members"][0]["kind"],
        "member"
    );
    assert_eq!(
        app.get("/channels/1/messages", &cookie).await.body[0]["body"],
        "corrected"
    );
    assert_eq!(
        id(&app.send(1, &cookie, "original", "legacy", None).await.body),
        1
    );
    assert_eq!(
        app.send(1, &cookie, "corrected", "legacy", None)
            .await
            .status,
        409
    );
    let hook = create_hook(&app, &cookie, 1).await;
    assert_eq!(
        ingest(&app, &hook, json!({"text":"after upgrade"}))
            .await
            .status,
        201
    );
    db.pragma_update(None, "user_version", 4).unwrap();
    assert!(rill_chat::service(&path, false).is_err());
    assert_eq!(version(&db), 4);
}

async fn create_hook(app: &App, owner: &str, channel: i64) -> Value {
    let reply = app
        .post(
            "/hooks",
            owner,
            json!({"name":"Reports","channel_id":channel}),
        )
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.headers[header::CACHE_CONTROL], "no-store");
    reply.body
}

async fn ingest(app: &App, hook: &Value, body: Value) -> Reply {
    let request = Request::post(format!("/api/hooks/{}/messages", id(hook)))
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", hook["secret"].as_str().unwrap()),
        )
        .body(Body::from(body.to_string()))
        .unwrap();
    app.request(request).await
}

async fn channel(app: &App, cookie: &str) -> i64 {
    id(&app.get("/state", cookie).await.body["channels"][0])
}

#[tokio::test]
async fn delivery() {
    let app = App::new();
    let owner = app.create("owner").await;
    let code = app.invite(&owner).await;
    let reader = app.join("reader", &code).await;
    let third = app.join("third", &code).await;
    let outside = app.create("outside").await;
    let room = id(&app.get("/state", &owner).await.body["channels"][1]);
    let hook = create_hook(&app, &owner, room).await;
    let reader_state = app.get("/state", &reader).await.body;
    let dm = id(&app
        .post("/dms", &owner, json!({"user_id":id(&reader_state["me"])}))
        .await
        .body);
    let mut stream = app.events(&reader).await;
    let mut third_stream = app.events(&third).await;
    let mut outside_stream = app.events(&outside).await;

    let private = app.send(dm, &owner, "Private note", "private", None).await;
    assert_eq!(
        id(&next_event(&mut stream).await.unwrap().1),
        id(&private.body)
    );
    let post = json!({"text":"図書館の報告\n次回\t予定","client_id":"daily"});
    let (a, b) = tokio::join!(
        ingest(&app, &hook, post.clone()),
        ingest(&app, &hook, post.clone())
    );
    let (fresh, retry) = if a.status == 201 { (a, b) } else { (b, a) };
    let message_id = fresh.body["message_id"].as_i64().unwrap();
    assert_eq!(fresh.status, 201);
    assert_eq!(
        fresh.body,
        json!({"ok":true,"message_id":message_id,"duplicate":false})
    );
    assert_eq!(retry.status, 200);
    assert_eq!(
        retry.body,
        json!({"ok":true,"message_id":message_id,"duplicate":true})
    );
    let (kind, event) = next_event(&mut stream).await.unwrap();
    assert_eq!(kind, "message");
    assert_eq!(id(&event), message_id);
    assert_eq!(event["channel_id"], room);
    assert!(event["parent_id"].is_null());
    assert_eq!(event["body"], post["text"]);
    let bot = reader_state["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["kind"] == "bot")
        .unwrap();
    assert_eq!(event["author_id"], bot["id"]);
    assert_eq!(next_event(&mut third_stream).await.unwrap().1, event);
    assert_eq!(
        app.get(&format!("/channels/{room}/messages"), &reader)
            .await
            .body,
        json!([event])
    );
    let search = "/search?q=%E5%9B%B3%E6%9B%B8%E9%A4%A8";
    assert_eq!(app.get(search, &reader).await.body, json!([event]));
    assert_eq!(app.get(search, &outside).await.body, json!([]));
    assert_eq!(app.get("/search?q=Private", &third).await.body, json!([]));
    assert_eq!(
        ingest(&app, &hook, json!({"text":"other","client_id":"daily"}))
            .await
            .status,
        409
    );
    for _ in 0..2 {
        let next = ingest(&app, &hook, json!({"text":"without a key"})).await;
        assert_eq!(next.status, 201);
        assert_eq!(
            next_event(&mut stream).await.unwrap().1["id"],
            next.body["message_id"]
        );
    }
    let outside_room = channel(&app, &outside).await;
    let marker = app
        .send(outside_room, &outside, "Marker", "marker", None)
        .await;
    assert_eq!(
        next_event(&mut outside_stream).await.unwrap().1,
        marker.body
    );
}

#[tokio::test]
async fn lifecycle() {
    let app = App::new();
    let owner = app.create("owner").await;
    let room = channel(&app, &owner).await;
    let hook = create_hook(&app, &owner, room).await;
    let hook_id = id(&hook);
    let path = format!("/hooks/{hook_id}");
    let post = json!({"text":"record"});
    assert!(hook["last_used_at"].is_null());
    let mut public = hook.clone();
    assert!(public.as_object_mut().unwrap().remove("secret").is_some());
    assert!(app.get("/hooks", &owner).await.body == json!([public]));
    let original = ingest(&app, &hook, post.clone()).await;
    assert_eq!(original.status, 201);
    let current = format!("{path}/messages");
    let wrong = json!({"id":hook_id,"secret":"incorrect"});
    let failure = ingest(&app, &wrong, post.clone()).await;
    assert_eq!(failure.status, 401);
    let unknown = json!({"id":hook_id+100,"secret":hook["secret"]});
    for reply in [
        ingest(&app, &unknown, post.clone()).await,
        ingest(&app, &unknown, json!({})).await,
        ingest(&app, &wrong, json!({})).await,
        app.post(&current, &owner, post.clone()).await,
        app.post("/hooks/not-a-number/messages", "", post.clone())
            .await,
        app.post("/hooks/%FF/messages", "", post.clone()).await,
    ] {
        assert_eq!(reply.status, 401);
        assert!(reply.bytes == failure.bytes);
    }
    for action in ["rotate", "revoke"] {
        let malformed = Request::post(format!("/api{path}/{action}"))
            .header(header::COOKIE, &owner)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{"))
            .unwrap();
        assert_eq!(app.request(malformed).await.status, 400);
    }
    assert_eq!(ingest(&app, &hook, post.clone()).await.status, 201);
    let rotated = app.post(&format!("{path}/rotate"), &owner, json!({})).await;
    assert_eq!(rotated.status, 200);
    assert!(rotated.body["secret"].as_str().is_some());
    assert!(rotated.body["secret"] != hook["secret"]);
    let old = ingest(&app, &hook, post.clone()).await;
    assert_eq!(old.status, 401);
    assert_eq!(old.bytes, failure.bytes);
    let active = json!({"id":hook_id,"secret":rotated.body["secret"]});
    assert_eq!(ingest(&app, &active, post.clone()).await.status, 201);
    let db = Connection::open(&app.path).unwrap();
    let stored: String = db
        .query_row(
            "SELECT secret_hash FROM webhooks WHERE id=?",
            [hook_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(stored == hex::encode(Sha256::digest(active["secret"].as_str().unwrap())));
    let revoked = app.post(&format!("{path}/revoke"), &owner, json!({})).await;
    assert_eq!(revoked.status, 200);
    assert_eq!(revoked.body["revoked"], true);
    let denied = ingest(&app, &active, post).await;
    assert_eq!(denied.status, 401);
    assert!(denied.bytes == failure.bytes);
    let invalid = ingest(&app, &active, json!({})).await;
    assert_eq!(invalid.status, 401);
    assert!(invalid.bytes == failure.bytes);
    assert_eq!(
        app.post(&format!("{path}/rotate"), &owner, json!({}))
            .await
            .status,
        404
    );
    let list = app.get("/hooks", &owner).await;
    assert!(list.body == json!([revoked.body]));
    assert_eq!(list.body[0].as_object().unwrap().len(), 6);
    for key in [
        "id",
        "name",
        "channel_id",
        "created_at",
        "last_used_at",
        "revoked",
    ] {
        assert!(list.body[0].get(key).is_some());
    }
    let history = app
        .get(&format!("/channels/{room}/messages"), &owner)
        .await
        .body;
    assert_eq!(history[0]["id"], original.body["message_id"]);
    let state = app.get("/state", &owner).await.body;
    assert!(
        state["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["id"] == history[0]["author_id"]
                && u["name"] == "Reports"
                && u["kind"] == "bot")
    );
}

#[tokio::test]
async fn ownership() {
    let app = App::new();
    let owner = app.create("owner").await;
    let peer = app.join("peer", &app.invite(&owner).await).await;
    let outside = app.create("outside").await;
    let room = channel(&app, &owner).await;
    let other_room = channel(&app, &outside).await;
    let peer_state = app.get("/state", &peer).await.body;
    let dm = id(&app
        .post("/dms", &owner, json!({"user_id":id(&peer_state["me"])}))
        .await
        .body);
    let hook = create_hook(&app, &owner, room).await;
    for (cookie, status) in [("", 401), (peer.as_str(), 403)] {
        assert_eq!(app.get("/hooks", cookie).await.status, status);
        assert_eq!(
            app.post("/hooks", cookie, json!({"name":"Tools","channel_id":room}))
                .await
                .status,
            status
        );
        for action in ["rotate", "revoke"] {
            assert_eq!(
                app.post(&format!("/hooks/{}/{action}", id(&hook)), cookie, json!({}))
                    .await
                    .status,
                status
            );
        }
    }
    for action in ["rotate", "revoke"] {
        assert_eq!(
            app.post(
                &format!("/hooks/{}/{action}", id(&hook)),
                &outside,
                json!({})
            )
            .await
            .status,
            404
        );
    }
    assert_eq!(app.get("/hooks", &outside).await.body, json!([]));
    for target in [dm, other_room] {
        assert_eq!(
            app.post(
                "/hooks",
                &owner,
                json!({"name":"Tools","channel_id":target})
            )
            .await
            .status,
            404
        );
    }
    for name in ["".to_owned(), "報".repeat(49)] {
        assert_eq!(
            app.post("/hooks", &owner, json!({"name":name,"channel_id":room}))
                .await
                .status,
            400
        );
    }
    for _ in 1..19 {
        create_hook(&app, &owner, room).await;
    }
    let last = || app.post("/hooks", &owner, json!({"name":"Tools","channel_id":room}));
    let (a, b) = tokio::join!(last(), last());
    assert!(matches!(
        (a.status.as_u16(), b.status.as_u16()),
        (200, 409) | (409, 200)
    ));
    assert_eq!(
        app.get("/hooks", &owner)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        20
    );
    assert_eq!(
        app.get("/state", &owner).await.body["members"]
            .as_array()
            .unwrap()
            .len(),
        22
    );
    create_hook(&app, &outside, other_room).await;
    assert_eq!(
        app.post(&format!("/hooks/{}/revoke", id(&hook)), &owner, json!({}))
            .await
            .status,
        200
    );
    create_hook(&app, &owner, room).await;
}

#[tokio::test]
async fn bot_isolation() {
    let app = App::new();
    let owner = app.create("owner").await;
    let room = channel(&app, &owner).await;
    let hook = create_hook(&app, &owner, room).await;
    let state = app.get("/state", &owner).await.body;
    let member = &state["members"][0];
    let bot = &state["members"][1];
    assert_eq!(member["kind"], "member");
    assert_eq!(bot["kind"], "bot");
    let handle = bot["handle"].as_str().unwrap();
    assert!(
        handle.starts_with("bot-")
            && handle.len() == 12
            && handle[4..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    assert_eq!(
        app.post("/dms", &owner, json!({"user_id":id(bot)}))
            .await
            .status,
        404
    );
    let db = Connection::open(&app.path).unwrap();
    let hash: String = db
        .query_row(
            "SELECT password_hash FROM users WHERE id=?",
            [id(bot)],
            |r| r.get(0),
        )
        .unwrap();
    assert!(argon2::PasswordHash::new(&hash).is_err());
    // Even a valid password hash cannot turn a bot into a login identity.
    db.execute(
        "UPDATE users SET password_hash=(SELECT password_hash FROM users WHERE id=?) WHERE id=?",
        (id(member), id(bot)),
    )
    .unwrap();
    let unknown = app
        .post(
            "/auth/login",
            "",
            json!({"handle":"absent","password":PASSWORD}),
        )
        .await;
    let denied = app
        .post(
            "/auth/login",
            "",
            json!({"handle":handle,"password":PASSWORD}),
        )
        .await;
    assert_eq!(denied.status, 401);
    assert_eq!(denied.bytes, unknown.bytes);
    assert!(denied.cookie.is_empty());
    for path in [
        "/api/state",
        "/api/events",
        &format!("/api/channels/{room}/messages"),
    ] {
        let req = Request::get(path)
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", hook["secret"].as_str().unwrap()),
            )
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.request(req).await.status, 401);
    }
    // Defense in depth: even a session row that points at a bot never authenticates.
    db.execute(
        "UPDATE sessions SET user_id=? WHERE user_id=?",
        (id(bot), id(member)),
    )
    .unwrap();
    assert_eq!(app.get("/state", &owner).await.status, 401);
    assert_eq!(
        app.get(&format!("/channels/{room}/messages"), &owner)
            .await
            .status,
        401
    );
}

#[tokio::test]
async fn authorization_header_count() {
    let app = App::new();
    let owner = app.create("owner").await;
    let room = channel(&app, &owner).await;
    let hook = create_hook(&app, &owner, room).await;
    let valid = format!("Bearer {}", hook["secret"].as_str().unwrap());
    let post = |values: &[&str]| {
        let mut request = Request::post(format!("/api/hooks/{}/messages", id(&hook)))
            .header(header::CONTENT_TYPE, "application/json");
        for value in values {
            request = request.header(header::AUTHORIZATION, *value);
        }
        request
            .body(Body::from(json!({"text":"one header"}).to_string()))
            .unwrap()
    };
    let count = async || {
        let reply = app.get(&format!("/channels/{room}/messages"), &owner).await;
        reply.body.as_array().unwrap().len()
    };
    let before = count().await;
    let wrong = app.request(post(&["Bearer wrong"])).await;
    assert_eq!(wrong.status, 401);
    // Two headers are ambiguous whichever one carries the real key, and the answer stays uniform.
    for values in [
        [valid.as_str(), "Bearer wrong"],
        ["Bearer wrong", valid.as_str()],
        [valid.as_str(), valid.as_str()],
    ] {
        let reply = app.request(post(&values)).await;
        assert_eq!(reply.status, 401);
        assert_eq!(reply.bytes, wrong.bytes);
    }
    assert_eq!(count().await, before);
    assert_eq!(app.request(post(&[valid.as_str()])).await.status, 201);
    assert_eq!(count().await, before + 1);
}

#[tokio::test]
async fn post_limits() {
    let app = App::new();
    let owner = app.create("owner").await;
    let room = channel(&app, &owner).await;
    let hook = create_hook(&app, &owner, room).await;
    let path = format!("/api/hooks/{}/messages", id(&hook));
    for (mime, body, status) in [
        ("text/plain", "{}".into(), 415),
        ("application/json", "{".into(), 400),
        (
            "application/json",
            json!({"text":"x".repeat(65536)}).to_string(),
            413,
        ),
    ] {
        let req = Request::post(&path)
            .header(header::CONTENT_TYPE, mime)
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", hook["secret"].as_str().unwrap()),
            )
            .body(Body::from(body))
            .unwrap();
        assert_eq!(app.request(req).await.status, status);
    }
    let cross_site = Request::post(&path)
        .header(header::CONTENT_TYPE, "application/json")
        .header("sec-fetch-site", "cross-site")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", hook["secret"].as_str().unwrap()),
        )
        .body(Body::from(r#"{"text":"notice"}"#))
        .unwrap();
    assert_eq!(app.request(cross_site).await.status, 403);
    for body in [
        json!({"text":" "}),
        json!({"text":"a\u{7f}b"}),
        json!({"text":"あ".repeat(4001)}),
        json!({"text":"ok","client_id":""}),
    ] {
        assert_eq!(ingest(&app, &hook, body).await.status, 400);
    }
    let db = Connection::open(&app.path).unwrap();
    let last_used = || app.get("/hooks", &owner);
    assert!(last_used().await.body[0]["last_used_at"].is_null());
    let post = json!({"text":"あ".repeat(4000)});
    assert_eq!(ingest(&app, &hook, post).await.status, 201);
    let first = last_used().await.body[0]["last_used_at"].as_i64().unwrap();
    let previous = first - 30_000;
    db.execute(
        "UPDATE webhooks SET last_used_at=? WHERE id=?",
        (previous, id(&hook)),
    )
    .unwrap();
    for _ in 1..10 {
        assert_eq!(
            ingest(&app, &hook, json!({"text":"notice"})).await.status,
            201
        );
    }
    assert_eq!(last_used().await.body[0]["last_used_at"], previous);
    let limited = ingest(&app, &hook, json!({"text":"notice"})).await;
    assert_eq!(limited.status, 429);
    assert!(matches!(
        limited.headers[header::RETRY_AFTER].to_str().unwrap(),
        "1" | "2"
    ));
    let second = create_hook(&app, &owner, room).await;
    db.execute(
        "UPDATE webhooks SET last_used_at=? WHERE id=?",
        (first - 60_000, id(&second)),
    )
    .unwrap();
    assert_eq!(
        ingest(&app, &second, json!({"text":"other"})).await.status,
        201
    );
    let hooks = last_used().await.body;
    let updated = hooks
        .as_array()
        .unwrap()
        .iter()
        .find(|h| id(h) == id(&second))
        .unwrap();
    assert!(updated["last_used_at"].as_i64().unwrap() >= first);
}

#[tokio::test]
async fn commit_order() {
    let app = App::new();
    let owner = app.create("owner").await;
    let room = channel(&app, &owner).await;
    let hook = create_hook(&app, &owner, room).await;
    let mut stream = app.events(&owner).await;
    let db = Connection::open(&app.path).unwrap();
    // Allow the insert to succeed and fail only when SQLite checks the commit.
    db.execute_batch(
        "CREATE TABLE commit_check (id INTEGER REFERENCES messages(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TRIGGER failed_commit AFTER INSERT ON messages WHEN new.client_id='rollback'
         BEGIN INSERT INTO commit_check VALUES(-1); END;"
    ).unwrap();
    assert_eq!(
        ingest(
            &app,
            &hook,
            json!({"text":"Pending report","client_id":"rollback"})
        )
        .await
        .status,
        500
    );
    assert!(app.get("/hooks", &owner).await.body[0]["last_used_at"].is_null());
    assert_eq!(
        app.get(&format!("/channels/{room}/messages"), &owner)
            .await
            .body,
        json!([])
    );
    let marker = app.send(room, &owner, "Next message", "marker", None).await;
    assert_eq!(next_event(&mut stream).await.unwrap().1, marker.body);
}
