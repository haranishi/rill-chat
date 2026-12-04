use super::*;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn init(path: &Path, handle: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rill-chat"));
    cmd.env("RILL_DB", path)
        .env("RILL_ENV", "development")
        .env("RILL_SIGNUP", "closed")
        .env_remove("RILL_INIT_PASSWORD")
        .args([
            "init-workspace",
            "--workspace",
            "Studio",
            "--name",
            "Owner",
            "--handle",
            handle,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

#[tokio::test]
async fn closed_signup() {
    let mut app = App::new();
    let owner = app.create("owner").await;
    app.service =
        rill_chat::service_with_signup(&app.path, false, rill_chat::Signup::Closed).unwrap();
    let response = app
        .post(
            "/auth/create",
            "",
            json!({"workspace":"Second","handle":"second","name":"Second","password":PASSWORD}),
        )
        .await;
    assert_eq!(response.status, 403);
    assert!(
        response.body["error"]
            .as_str()
            .unwrap()
            .contains("ワークスペース")
    );
    assert!(response.cookie.is_empty());
    assert_eq!(app.post("/auth/create", "", json!({})).await.status, 403);
    let peer = app.join("peer", &app.invite(&owner).await).await;
    assert_eq!(
        app.get("/state", &peer).await.body["members"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn init_rollback() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("existing.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(include_str!("../../src/schema.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../src/schema_v2.sql"))
        .unwrap();
    db.execute("INSERT INTO workspaces(name) VALUES(?)", ["Studio"])
        .unwrap();
    let original = std::fs::read(&path).unwrap();
    let output = init(&path, "owner")
        .env("RILL_INIT_PASSWORD", PASSWORD)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("ワークスペース")
    );
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert!(db.prepare("SELECT kind FROM users").is_err());
    assert!(std::fs::read(&path).unwrap() == original);
}

#[tokio::test]
async fn first_workspace() {
    let mut app = App::new();
    let path = app._temp.path().join("init.sqlite3");
    // Whitespace belongs to the password; only the first line ending is removed.
    let password = "  first owner password  ";
    let mut child = init(&path, "First").stdin(Stdio::piped()).spawn().unwrap();
    write!(child.stdin.take().unwrap(), "{password}\r\nignored\n").unwrap();
    let first = child.wait_with_output().unwrap();
    assert!(first.status.success());
    let message = String::from_utf8(first.stdout).unwrap();
    assert!(message.contains("Studio") && message.contains("first"));
    assert!(!message.contains(password));
    assert!(first.stderr.is_empty());
    let again = init(&path, "second")
        .env("RILL_INIT_PASSWORD", PASSWORD)
        .output()
        .unwrap();
    assert!(!again.status.success());
    assert!(!String::from_utf8(again.stderr).unwrap().contains(PASSWORD));
    let db = rusqlite::Connection::open(&path).unwrap();
    for (sql, total) in [
        ("SELECT count(*) FROM workspaces", 1),
        ("SELECT count(*) FROM users", 1),
        ("SELECT count(*) FROM channels", 3),
        ("SELECT count(*) FROM sessions", 0),
    ] {
        assert_eq!(
            db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap(),
            total
        );
    }
    app.service = rill_chat::service_with_signup(&path, false, rill_chat::Signup::Closed).unwrap();
    let login = app
        .post(
            "/auth/login",
            "",
            json!({"handle":"first","password":password}),
        )
        .await;
    assert_eq!(login.status, 200);
    let state = app.get("/state", &login.cookie).await.body;
    assert_eq!(state["workspace"]["owner_id"], state["me"]["id"]);
}

#[test]
fn init_race() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("race.sqlite3");
    // Begin with a migrated, empty database as on an already running closed host.
    drop(rill_chat::service(&path, false).unwrap());
    let children = ["first", "second"].map(|who| {
        init(&path, who)
            .env("RILL_INIT_PASSWORD", PASSWORD)
            .spawn()
            .unwrap()
    });
    let [a, b] = children.map(|child| child.wait_with_output().unwrap());
    assert_ne!(a.status.success(), b.status.success());
    let failure = if a.status.success() { b } else { a };
    assert!(
        String::from_utf8(failure.stderr)
            .unwrap()
            .contains("ワークスペース")
    );
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM workspaces", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn open_signup_warning() {
    // An invalid bind address stops the server right after the startup checks.
    let temp = tempfile::tempdir().unwrap();
    let stderr = |env: &str, signup: Option<&str>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rill-chat"));
        cmd.env("RILL_ENV", env)
            .env("RILL_BIND", "invalid bind address")
            .env("RILL_DB", temp.path().join(format!("{env}.sqlite3")))
            .env_remove("RILL_SIGNUP");
        if let Some(signup) = signup {
            cmd.env("RILL_SIGNUP", signup);
        }
        let output = cmd.output().unwrap();
        assert!(!output.status.success());
        String::from_utf8(output.stderr).unwrap()
    };
    assert!(stderr("production", None).contains("RILL_SIGNUP is open"));
    assert!(stderr("production", Some("open")).contains("RILL_SIGNUP is open"));
    assert!(!stderr("production", Some("closed")).contains("RILL_SIGNUP is open"));
    assert!(!stderr("development", None).contains("RILL_SIGNUP is open"));
}

#[test]
fn startup_options() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("options.sqlite3");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rill-chat"));
    let output = cmd
        .env("RILL_ENV", "development")
        .env("RILL_BIND", "invalid bind address")
        .env("RILL_DB", &path)
        .env("RILL_SIGNUP", "other")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("RILL_SIGNUP")
    );
    for (handle, password) in [("ok", PASSWORD), ("owner", "short")] {
        let output = init(&path, handle)
            .env("RILL_INIT_PASSWORD", password)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(!String::from_utf8(output.stderr).unwrap().contains(password));
    }
    assert!(!path.exists());
    assert!(
        init(&path, "owner")
            .env("RILL_SIGNUP", "open")
            .env("RILL_INIT_PASSWORD", PASSWORD)
            .status()
            .unwrap()
            .success()
    );
}
