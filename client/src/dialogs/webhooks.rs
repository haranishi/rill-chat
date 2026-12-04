use super::{
    FEEDBACK, current, disabled, field, focus_first, generation, invalidate, modal, primary, show,
    val,
};
use crate::{
    api, dom, runtime,
    view::{day_label, esc, icon, time_label},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{cell::RefCell, fmt::Write};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, HtmlElement, HtmlInputElement};

#[derive(Clone, Deserialize)]
struct Hook {
    id: i64,
    name: String,
    channel_id: i64,
    last_used_at: Option<i64>,
    revoked: bool,
}

/// The two replies that carry a secret. Every field is required, so a malformed reply is an error and never a wrong example.
#[derive(Deserialize)]
struct Created {
    id: i64,
    secret: String,
}

#[derive(Deserialize)]
struct Rotated {
    secret: String,
}

struct Pending {
    id: i64,
    name: String,
    rotate: bool,
    focus: String,
}

thread_local! {
    static HOOKS: RefCell<Vec<Hook>> = const { RefCell::new(Vec::new()) };
    static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
}

/// Forget the list and any open question when the dialog closes or changes.
pub(super) fn clear() {
    PENDING.with(|pending| pending.borrow_mut().take());
    HOOKS.with(|hooks| hooks.borrow_mut().clear());
}

/// What to tell the person after the list is loaded again.
enum Notice {
    Failed(String),
    Done(String),
}

pub(super) fn open() {
    open_with(None);
}

fn open_with(notice: Option<Notice>) {
    if !runtime::state().is_owner() {
        return;
    }
    let id = show(
        "連携（Webhook）",
        r#"<div id="hooks-body"><p class="muted" role="status">読み込み中…</p></div>"#,
        "",
    );
    spawn_local(async move {
        match api::get::<Vec<Hook>>("/hooks").await {
            Ok(hooks) if current(id) => render(&hooks, notice.as_ref()),
            Err(err) if current(id) => failed(&err.message),
            _ => {}
        }
    });
}

fn failed(message: &str) {
    dom::set_html(
        "hooks-body",
        &format!(
            r#"<p class="form-error" role="alert">{}</p><button type="button" id="hooks-retry" class="secondary">再読み込み</button>"#,
            esc(message)
        ),
    );
    dom::focus("hooks-retry");
}

fn channel_label(id: i64) -> String {
    runtime::state()
        .channels
        .iter()
        .find(|room| room.id == id)
        .map(|room| format!("#{}", room.name))
        .unwrap_or_else(|| format!("チャンネル {id}"))
}

fn posted(ms: Option<i64>) -> String {
    match ms {
        Some(ms) => format!("{} {}", day_label(ms), time_label(ms)),
        None => "まだ投稿なし".into(),
    }
}

fn buttons(hook: &Hook) -> String {
    if hook.revoked {
        r#"<button type="button" class="secondary" disabled>秘密を作り直す</button><button type="button" class="secondary" disabled>失効する</button>"#.into()
    } else {
        format!(
            r#"<button type="button" class="secondary" data-rotate="{id}">秘密を作り直す</button><button type="button" class="secondary" data-revoke="{id}">失効する</button>"#,
            id = hook.id
        )
    }
}

/// While a request runs, the rows ignore clicks so that two answers never compete for the screen.
fn busy(on: bool) {
    let Some(list) = dom::document()
        .query_selector("#hooks-body .hook-list")
        .ok()
        .flatten()
    else {
        return;
    };
    let _ = if on {
        list.set_attribute("inert", "")
    } else {
        list.remove_attribute("inert")
    };
}

fn render(hooks: &[Hook], notice: Option<&Notice>) {
    HOOKS.with(|saved| *saved.borrow_mut() = hooks.to_vec());
    let mut list = String::new();
    if hooks.is_empty() {
        list.push_str(r#"<p class="muted" role="status">まだ連携はありません。</p>"#);
    } else {
        list.push_str(r#"<ul class="hook-list" aria-label="連携の一覧">"#);
        for hook in hooks {
            let state = if hook.revoked { "失効" } else { "有効" };
            let _ = write!(
                list,
                r#"<li class="hook-row" data-hook="{}"><div class="hook-main"><b>{}</b><span class="role">{state}</span></div><small>{}</small><small>最後の投稿：{}</small><div class="hook-actions">{}</div></li>"#,
                hook.id,
                esc(&hook.name),
                esc(&channel_label(hook.channel_id)),
                esc(&posted(hook.last_used_at)),
                buttons(hook)
            );
        }
        list.push_str("</ul>");
    }
    let mut options = String::new();
    for room in runtime::state()
        .channels
        .iter()
        .filter(|room| room.kind == "channel")
    {
        let _ = write!(
            options,
            r#"<option value="{}">#{}</option>"#,
            room.id,
            esc(&room.name)
        );
    }
    let form = if options.is_empty() {
        r#"<p class="muted">投稿先にできるチャンネルがありません。</p>"#.into()
    } else {
        format!(
            r#"<form id="hook-form" aria-label="連携を作成">{}<label class="field"><span>送り先チャンネル</span><select name="channel_id" required>{options}</select></label>{FEEDBACK}{}</form>"#,
            field(
                "名前",
                "name",
                r#"maxlength="48" autocomplete="off" placeholder="例）問い合わせ通知""#
            ),
            primary("作成する")
        )
    };
    // The message sits at the top and takes the focus, so it is read out and never lost below a long list.
    let note = match notice {
        Some(Notice::Failed(message)) => format!(
            r#"<p id="hooks-notice" class="hook-notice" role="alert" tabindex="-1">{}</p>"#,
            esc(message)
        ),
        Some(Notice::Done(message)) => format!(
            r#"<p id="hooks-notice" class="hook-done" role="status" tabindex="-1">{}</p>"#,
            esc(message)
        ),
        None => String::new(),
    };
    dom::set_html(
        "hooks-body",
        &format!(
            r#"{note}<p class="dialog-lead">問い合わせフォームなどの通知を、1つのチャンネルへつなぎます。秘密は作成したときと作り直したときだけ表示します。</p>{list}{form}"#
        ),
    );
    if notice.is_some() {
        dom::focus("hooks-notice");
    } else {
        focus_first();
    }
}

/// The secret exists only now, so show it even if the dialog was closed or replaced while the request ran.
fn show_secret(hook_id: i64, secret: &str) {
    if dom::get("hooks-body").is_none() || !modal().is_some_and(|dialog| dialog.open()) {
        show("連携（Webhook）", r#"<div id="hooks-body"></div>"#, "");
    } else {
        // Any other answer still on its way is now out of date.
        invalidate();
    }
    let origin = dom::window().location().origin().unwrap_or_default();
    let curl = format!(
        "curl -sS \\\n  -H \"Authorization: Bearer {secret}\" \\\n  '{origin}/api/hooks/{hook_id}/messages' \\\n  --json '{{\"text\":\"こんにちは\",\"client_id\":\"notice-1\"}}'"
    );
    dom::set_html(
        "hooks-body",
        &format!(
            r#"<p id="secret-warning" class="dialog-lead" tabindex="-1">この秘密は今だけ表示されます。閉じると二度と表示されません。</p><label class="field"><span>秘密</span><input id="hook-secret" readonly spellcheck="false" autocomplete="off" aria-describedby="secret-warning"></label><button type="button" id="copy-hook-secret" class="secondary">{}コピー</button><p id="hook-copy-status" class="muted" role="status"></p><h3>送信例</h3><pre class="hook-example">{}</pre><button type="button" id="hooks-back" class="primary">一覧に戻る</button>"#,
            icon("copy"),
            esc(&curl)
        ),
    );
    if let Some(input) =
        dom::get("hook-secret").and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
    {
        input.set_value(secret);
    }
    dom::focus("secret-warning");
}

pub(super) async fn create(data: &web_sys::FormData, id: u64) -> Result<(), api::Error> {
    let channel_id = val(data, "channel_id").parse::<i64>().unwrap_or(0);
    busy(true);
    match api::post::<Created>(
        "/hooks",
        &json!({"name": val(data, "name").trim(), "channel_id": channel_id}),
    )
    .await
    {
        Ok(created) => {
            show_secret(created.id, &created.secret);
            Ok(())
        }
        Err(err) => {
            if current(id) {
                busy(false);
            }
            Err(err)
        }
    }
}

fn actions(id: i64) -> Option<Element> {
    dom::document()
        .query_selector(&format!("[data-hook='{id}'] .hook-actions"))
        .ok()
        .flatten()
}

pub(super) fn ask(id: i64, rotate: bool, button: &Element) {
    // One question at a time. Without this, Confirm in the first row would act on the second.
    cancel();
    let Some(actions) = button.closest(".hook-actions").ok().flatten() else {
        return;
    };
    let focus = format!(
        "[data-hook='{id}'] [data-{}]",
        if rotate { "rotate" } else { "revoke" }
    );
    let name = HOOKS.with(|hooks| {
        hooks
            .borrow()
            .iter()
            .find(|hook| hook.id == id)
            .map(|hook| hook.name.clone())
            .unwrap_or_default()
    });
    PENDING.with(|pending| {
        *pending.borrow_mut() = Some(Pending {
            id,
            name,
            rotate,
            focus,
        });
    });
    let (title, label) = if rotate {
        (
            "今の秘密はすぐに使えなくなります。新しい秘密を1回だけ表示します。よろしいですか？",
            "作り直す",
        )
    } else {
        (
            "失効すると、今の秘密では投稿できなくなります。過去の投稿は残ります。よろしいですか？",
            "失効する",
        )
    };
    if let Some(form) = dom::get("hook-form") {
        let _ = form.set_attribute("inert", "");
    }
    actions.set_inner_html(&format!(
        r#"<div class="hook-confirm" role="group" aria-labelledby="hook-confirm-title"><p id="hook-confirm-title">{title}</p><button type="button" id="hook-confirm" class="secondary">{label}</button><button type="button" id="hook-cancel" class="secondary">キャンセル</button></div>"#
    ));
    dom::focus("hook-confirm");
}

fn restore(pending: Pending) {
    if let Some(form) = dom::get("hook-form") {
        let _ = form.remove_attribute("inert");
    }
    let Some(hook) = HOOKS.with(|hooks| {
        hooks
            .borrow()
            .iter()
            .find(|hook| hook.id == pending.id)
            .cloned()
    }) else {
        return;
    };
    if let Some(actions) = actions(pending.id) {
        actions.set_inner_html(&buttons(&hook));
    }
    if let Some(el) = dom::document()
        .query_selector(&pending.focus)
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlElement>().ok())
    {
        let _ = el.focus();
    }
}

pub(super) fn cancel() {
    if let Some(pending) = PENDING.with(|pending| pending.borrow_mut().take()) {
        restore(pending);
    }
}

pub(super) fn cancel_escape() -> bool {
    let pending = PENDING.with(|pending| pending.borrow_mut().take());
    let Some(pending) = pending else {
        return false;
    };
    restore(pending);
    true
}

/// After a failed change the list on screen may be out of date (a 404, for example), so load it again and say what happened.
fn reload_with_error(id: u64, message: &str) {
    if current(id) {
        open_with(Some(Notice::Failed(message.to_owned())));
    }
}

pub(super) fn confirm() {
    let Some(pending) = PENDING.with(|pending| pending.borrow_mut().take()) else {
        return;
    };
    let id = generation();
    if let Some(button) = dom::get("hook-confirm") {
        disabled(&button, true);
    }
    if let Some(button) = dom::get("hook-cancel") {
        disabled(&button, true);
    }
    busy(true);
    spawn_local(async move {
        if pending.rotate {
            let path = format!("/hooks/{}/rotate", pending.id);
            match api::post::<Rotated>(&path, &json!({})).await {
                Ok(rotated) => show_secret(pending.id, &rotated.secret),
                Err(err) => reload_with_error(id, &err.message),
            }
        } else {
            let path = format!("/hooks/{}/revoke", pending.id);
            match api::post::<Value>(&path, &json!({})).await {
                Ok(_) => {
                    // The toast hides behind the dialog, so the message goes into the dialog itself.
                    if current(id) {
                        open_with(Some(Notice::Done(format!(
                            "連携「{}」を失効しました。",
                            pending.name
                        ))));
                    }
                }
                Err(err) => reload_with_error(id, &err.message),
            }
        }
    });
}

pub(super) fn copy_secret() {
    let Some(input) = dom::get("hook-secret").and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
    else {
        return;
    };
    let text = input.value();
    spawn_local(async move {
        let wrote = super::sharing::write_clipboard(&text).await;
        if !wrote {
            // The browser refused. Keep this screen and select the secret so that the person can copy it by hand.
            input.select();
            let _ = input.focus();
        }
        dom::set_text(
            "hook-copy-status",
            if wrote {
                "コピーしました。"
            } else {
                "コピーできませんでした。選択された秘密を、手動でコピーしてください。"
            },
        );
    });
}
