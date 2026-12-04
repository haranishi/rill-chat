use crate::{
    AppState,
    auth::{SessionKey, digest, secret},
    events::Update,
    messages::{NewMessage, commit_message},
    model::{ApiError, Audience, Result, label, now_ms},
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State, rejection::PathRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use rand::{RngCore, rngs::OsRng};
use rusqlite::{OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const OWNER_ONLY: &str = "Webhookはワークスペースの管理者が管理できます。";
const PUBLIC_COLUMNS: &str = "id,name,channel_id,created_at,last_used_at,revoked_at IS NOT NULL";
const DUMMY_DIGEST: &str = "0000000000000000000000000000000000000000000000000000000000000000";

fn new_secret() -> String {
    format!("rwh_{}", secret())
}

fn same_digest(candidate: &str, stored: &str) -> Result<bool> {
    let fixed = |s: &[u8]| <[u8; 64]>::try_from(s).map_err(|_| ApiError::internal());
    let candidate = fixed(candidate.as_bytes())?;
    let stored = fixed(stored.as_bytes())?;
    Ok(all_bytes_zero(
        candidate.into_iter().zip(stored).map(|(a, b)| a ^ b),
    ))
}

fn all_bytes_zero(bytes: impl Iterator<Item = u8>) -> bool {
    // The optimizer must observe every byte even if an earlier byte already differs.
    bytes.fold(0, |diff, byte| diff | std::hint::black_box(byte)) == 0
}

fn hook_row(row: &Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": row.get::<_, i64>(0)?,
        "name": row.get::<_, String>(1)?,
        "channel_id": row.get::<_, i64>(2)?,
        "created_at": row.get::<_, i64>(3)?,
        "last_used_at": row.get::<_, Option<i64>>(4)?,
        "revoked": row.get::<_, bool>(5)?,
    }))
}

fn missing_hook() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "指定したWebhookが見つかりません。")
}

pub async fn list(
    State(s): State<AppState>,
    SessionKey(key): SessionKey,
) -> Result<Json<Vec<Value>>> {
    s.db.for_user(key, |c, member| {
        member.require_owner(c, OWNER_ONLY)?;
        let hooks = c
            .prepare_cached(&format!(
                "SELECT {PUBLIC_COLUMNS} FROM webhooks WHERE workspace_id=? ORDER BY id"
            ))?
            .query_map([member.workspace], hook_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Json(hooks))
    })
    .await
}

#[derive(Deserialize)]
pub struct NewHook {
    name: String,
    channel_id: i64,
}

fn create_bot(tx: &Transaction<'_>, workspace: i64, name: &str) -> Result<i64> {
    loop {
        let handle = format!("bot-{:08x}", OsRng.next_u32());
        // '!' cannot be parsed as an Argon2 password hash.
        let wrote = tx.execute(
            "INSERT INTO users(workspace_id,name,handle,kind,password_hash) VALUES(?,?,?,'bot','!')
             ON CONFLICT(handle) DO NOTHING",
            params![workspace, name, handle],
        )?;
        if wrote == 1 {
            return Ok(tx.last_insert_rowid());
        }
    }
}

pub async fn create(
    State(s): State<AppState>,
    SessionKey(key): SessionKey,
    Json(input): Json<NewHook>,
) -> Result<Json<Value>> {
    let bus = s.updates.clone();
    s.db.for_user(key, move |c, member| {
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        member.require_owner(&tx, OWNER_ONLY)?;
        let name = label(&input.name, 48, "Webhook名は1〜48文字で入力してください。")?;
        tx.query_row(
            "SELECT 1 FROM channels WHERE id=? AND workspace_id=? AND dm_a IS NULL",
            (input.channel_id, member.workspace), |_| Ok(()),
        ).optional()?.ok_or_else(ApiError::missing)?;
        let active: i64 = tx.query_row(
            "SELECT count(*) FROM webhooks WHERE workspace_id=? AND revoked_at IS NULL",
            [member.workspace], |r| r.get(0),
        )?;
        if active >= 20 {
            return Err(ApiError::conflict("有効なWebhookは20件までです。"));
        }
        let bot = create_bot(&tx, member.workspace, &name)?;
        let raw = new_secret();
        let mut hook = tx.query_row(
            &format!("INSERT INTO webhooks(workspace_id,channel_id,bot_user_id,name,secret_hash,created_at)
                      VALUES(?,?,?,?,?,?) RETURNING {PUBLIC_COLUMNS}"),
            params![member.workspace, input.channel_id, bot, name, digest(&raw), now_ms()], hook_row,
        )?;
        tx.commit()?;
        bus.publish(Update::refresh(Audience::workspace(member.workspace), None));
        hook["secret"] = Value::String(raw);
        Ok(Json(hook))
    }).await
}

pub async fn rotate(
    State(s): State<AppState>,
    SessionKey(key): SessionKey,
    Path(id): Path<i64>,
    Json(_): Json<Map<String, Value>>,
) -> Result<Json<Value>> {
    s.db.for_user(key, move |c, member| {
        member.require_owner(c, OWNER_ONLY)?;
        let raw = new_secret();
        let changed = c.execute(
            "UPDATE webhooks SET secret_hash=? WHERE id=? AND workspace_id=? AND revoked_at IS NULL",
            params![digest(&raw), id, member.workspace],
        )?;
        if changed == 0 {
            return Err(missing_hook());
        }
        Ok(Json(json!({"secret":raw})))
    }).await
}

pub async fn revoke(
    State(s): State<AppState>,
    SessionKey(key): SessionKey,
    Path(id): Path<i64>,
    Json(_): Json<Map<String, Value>>,
) -> Result<Json<Value>> {
    let limits = s.hook_limits.clone();
    s.db.for_user(key, move |c, member| {
        member.require_owner(c, OWNER_ONLY)?;
        let hook = c
            .query_row(
                &format!(
                    "UPDATE webhooks SET revoked_at=coalesce(revoked_at,?)
                      WHERE id=? AND workspace_id=? RETURNING {PUBLIC_COLUMNS}"
                ),
                params![now_ms(), id, member.workspace],
                hook_row,
            )
            .optional()?
            .ok_or_else(missing_hook)?;
        limits.forget(id);
        Ok(Json(hook))
    })
    .await
}

// Each post consumes two seconds of capacity. A full bucket needs no stored state.
#[derive(Clone, Default)]
pub struct HookLimits(Arc<Mutex<Buckets>>);

#[derive(Default)]
struct Buckets {
    full_at: HashMap<i64, Instant>,
    by_expiry: BTreeSet<(Instant, i64)>,
}

impl Buckets {
    fn remove(&mut self, id: i64) {
        if let Some(time) = self.full_at.remove(&id) {
            self.by_expiry.remove(&(time, id));
        }
    }
}

impl HookLimits {
    fn retry_in(&self, id: i64, now: Instant) -> Option<Duration> {
        const INTERVAL: Duration = Duration::from_secs(2);
        const BURST: u32 = 10;
        let mut buckets = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // One request adds at most one entry. Reclaim one idle hook without scanning the map.
        if let Some(&(time, idle)) = buckets.by_expiry.first()
            && time <= now
        {
            buckets.remove(idle);
        }
        let full_at = buckets.full_at.get(&id).copied().unwrap_or(now);
        let debt = full_at.saturating_duration_since(now);
        let capacity_before_post = INTERVAL * (BURST - 1);
        if debt > capacity_before_post {
            return Some(debt - capacity_before_post);
        }
        let next = now + debt + INTERVAL;
        if let Some(previous) = buckets.full_at.insert(id, next) {
            buckets.by_expiry.remove(&(previous, id));
        }
        buckets.by_expiry.insert((next, id));
        None
    }

    fn forget(&self, id: i64) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    }
}

#[derive(Deserialize)]
struct Incoming {
    text: String,
    client_id: Option<String>,
}

struct HookTarget {
    id: i64,
    workspace: i64,
    channel: i64,
    bot: i64,
}

fn authenticate(tx: &Transaction<'_>, id: Option<i64>, candidate: &str) -> Result<HookTarget> {
    // A missing ID still yields a full row and goes through the same digest comparison.
    let (target, stored, active) = tx.query_row(
        "SELECT coalesce(w.id,0),coalesce(w.workspace_id,0),coalesce(w.channel_id,0),
                coalesce(w.bot_user_id,0),coalesce(w.secret_hash,?2),
                w.id IS NOT NULL AND w.revoked_at IS NULL
         FROM (SELECT 1) LEFT JOIN webhooks w ON w.id=?1",
        (id, DUMMY_DIGEST),
        |row| {
            let target = HookTarget {
                id: row.get(0)?,
                workspace: row.get(1)?,
                channel: row.get(2)?,
                bot: row.get(3)?,
            };
            Ok((target, row.get::<_, String>(4)?, row.get::<_, bool>(5)?))
        },
    )?;
    if same_digest(candidate, &stored)? & active {
        Ok(target)
    } else {
        Err(ApiError(
            StatusCode::UNAUTHORIZED,
            "Webhookの認証に失敗しました。",
        ))
    }
}

pub async fn ingest(
    State(s): State<AppState>,
    id: std::result::Result<Path<i64>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response> {
    let id = id.ok().map(|Path(id)| id);
    // Exactly one header counts. With two, a proxy and this server could disagree about which one is read.
    let mut authorization = headers.get_all(header::AUTHORIZATION).iter();
    let supplied = match (authorization.next(), authorization.next()) {
        (Some(value), None) => value
            .to_str()
            .ok()
            .and_then(|v| v.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
            .map_or("", |(_, value)| value),
        _ => "",
    };
    let candidate = digest(supplied);
    // Bytes enforces the API body limit. Report payload errors only after checking the key.
    let message = Json::<Incoming>::from_bytes(&body)
        .map_err(|error| ApiError::invalid_request(error.status()))
        .and_then(|Json(input)| {
            NewMessage {
                body: input.text,
                client_id: input.client_id.unwrap_or_else(secret),
                parent_id: None,
            }
            .validate()
        });
    let bus = s.updates.clone();
    let limits = s.hook_limits.clone();
    s.db.run(move |c| {
        // Rotation, revocation and posting serialize at this transaction boundary.
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let hook = authenticate(&tx, id, &candidate)?;
        let message = message?;
        if let Some(delay) = limits.retry_in(hook.id, Instant::now()) {
            let seconds = delay.as_secs() + u64::from(delay.subsec_nanos() > 0);
            let mut response = ApiError::busy().into_response();
            response.headers_mut().insert(header::RETRY_AFTER, seconds.into());
            return Ok(response);
        }
        let now = now_ms();
        tx.execute(
            "UPDATE webhooks SET last_used_at=?1 WHERE id=?2 AND (last_used_at IS NULL OR last_used_at<=?3)",
            params![now, hook.id, now - 60_000],
        )?;
        let audience = Audience::workspace(hook.workspace);
        let (posted, duplicate) = commit_message(tx, &bus, audience, hook.channel, hook.bot, message)?;
        let status = if duplicate { StatusCode::OK } else { StatusCode::CREATED };
        Ok((status, Json(json!({"ok":true,"message_id":posted.id,"duplicate":duplicate}))).into_response())
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

    #[test]
    fn secret_digest() {
        let raw = new_secret();
        let encoded = raw.strip_prefix("rwh_").unwrap();
        assert_eq!(encoded.len(), 43);
        assert_eq!(URL_SAFE_NO_PAD.decode(encoded).unwrap().len(), 32);
        assert!(new_secret() != raw);
        let hash = digest(&raw);
        assert_eq!(hash.len(), 64);
        assert!(same_digest(&hash, &hash).unwrap());
        for index in 0..64 {
            let mut different = hash.clone().into_bytes();
            different[index] = if different[index] == b'a' { b'b' } else { b'a' };
            assert!(!same_digest(&hash, std::str::from_utf8(&different).unwrap()).unwrap());
        }
        assert!(same_digest(&hash, "").is_err());
        let mut examined = 0;
        let mut bytes = [0; 64];
        bytes[0] = 1;
        assert!(!all_bytes_zero(
            bytes.into_iter().inspect(|_| examined += 1)
        ));
        assert_eq!(examined, 64);
    }

    #[test]
    fn refill() {
        let limits = HookLimits::default();
        let start = Instant::now();
        for _ in 0..10 {
            assert_eq!(limits.retry_in(1, start), None);
        }
        assert_eq!(limits.retry_in(1, start), Some(Duration::from_secs(2)));
        assert_eq!(
            limits.retry_in(1, start + Duration::from_millis(1999)),
            Some(Duration::from_millis(1))
        );
        assert_eq!(limits.retry_in(1, start + Duration::from_secs(2)), None);
        assert_eq!(
            limits.retry_in(1, start + Duration::from_secs(2)),
            Some(Duration::from_secs(2))
        );
        assert_eq!(limits.retry_in(2, start + Duration::from_secs(2)), None);
        limits.forget(1);
        // A series of one-off senders leaves only the last sender's debt.
        for id in 3..100 {
            assert_eq!(
                limits.retry_in(id, start + Duration::from_secs(id as u64 * 5)),
                None
            );
        }
        let buckets = limits.0.lock().unwrap();
        assert_eq!(buckets.full_at.len(), 1);
        assert_eq!(buckets.by_expiry.len(), 1);
        assert!(buckets.full_at.contains_key(&99));
    }
}
