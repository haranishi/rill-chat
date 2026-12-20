use axum::serve::ListenerExt;
use rill_chat::Signup;
use std::{
    env,
    error::Error,
    ffi::OsString,
    io::{self, BufRead, IsTerminal, Read},
    path::{Path, PathBuf},
};

const USAGE: &str =
    "Usage: rill-chat init-workspace --workspace NAME --name DISPLAY_NAME --handle HANDLE";

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bind = env::var("RILL_BIND").unwrap_or_else(|_| "127.0.0.1:3847".into());
    let db = env::var_os("RILL_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| "data/rill.sqlite3".into());
    let secure = match env::var("RILL_ENV").as_deref() {
        Ok("production") => true,
        Ok("development") | Err(env::VarError::NotPresent) => false,
        _ => return Err("RILL_ENV must be development or production".into()),
    };
    let signup = match env::var("RILL_SIGNUP").as_deref() {
        Ok("open") | Err(env::VarError::NotPresent) => Signup::Open,
        Ok("closed") => Signup::Closed,
        _ => return Err("RILL_SIGNUP must be open or closed".into()),
    };
    let mut args = env::args_os().skip(1);
    if let Some(command) = args.next() {
        if command != "init-workspace" {
            return Err(USAGE.into());
        }
        return initialize(&db, args);
    }
    if secure && matches!(signup, Signup::Open) {
        eprintln!(
            "Warning: RILL_SIGNUP is open, so any visitor can create a workspace. Set RILL_SIGNUP=closed on a public server."
        );
    }
    let service = rill_chat::service_with_signup(&db, secure, signup)?;
    let listener = tokio::net::TcpListener::bind(bind).await?;
    println!("Rill listening on http://{}", listener.local_addr()?);
    let listener = listener.tap_io(|socket| {
        if let Err(err) = socket.set_nodelay(true) {
            eprintln!("TCP_NODELAY unavailable ({:?})", err.kind());
        }
    });
    axum::serve(listener, service.router)
        .with_graceful_shutdown(async move {
            stop_signal().await;
            service.shutdown.send_replace(true);
        })
        .await?;
    Ok(())
}

fn initialize(db: &Path, mut args: impl Iterator<Item = OsString>) -> Result<(), Box<dyn Error>> {
    let (mut workspace, mut name, mut handle) = (None, None, None);
    while let Some(flag) = args.next() {
        let field = match flag.to_str() {
            Some("--workspace") => &mut workspace,
            Some("--name") => &mut name,
            Some("--handle") => &mut handle,
            _ => return Err(USAGE.into()),
        };
        let value = args
            .next()
            .and_then(|s| s.into_string().ok())
            .ok_or(USAGE)?;
        if field.replace(value).is_some() {
            return Err(USAGE.into());
        }
    }
    let (workspace, owner) = rill_chat::init_workspace(
        db,
        workspace.ok_or(USAGE)?,
        name.ok_or(USAGE)?,
        handle.ok_or(USAGE)?,
        init_password()?,
    )?;
    println!("Created workspace {workspace} (owner @{owner}).");
    Ok(())
}

fn init_password() -> Result<String, Box<dyn Error>> {
    match env::var("RILL_INIT_PASSWORD") {
        Ok(value) => return Ok(value),
        Err(env::VarError::NotUnicode(_)) => return Err("RILL_INIT_PASSWORD must be UTF-8".into()),
        Err(env::VarError::NotPresent) => (),
    }
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Err("Set RILL_INIT_PASSWORD or pipe one line of input.".into());
    }
    let mut line = String::new();
    // 128 UTF-8 characters, a CRLF, and one byte to detect overlong input.
    stdin.lock().take(128 * 4 + 3).read_line(&mut line)?;
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
    Ok(line)
}

async fn stop_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("register termination handler");
        tokio::select! { _=tokio::signal::ctrl_c()=>{}, _=term.recv()=>{} }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
