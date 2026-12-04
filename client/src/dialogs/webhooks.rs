use super::{
    FEEDBACK, current, disabled, error, field, focus_first, generation, primary, show, val,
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

struct Pending {
    id: i64,
    rotate: bool,
    focus: String,
}

thread_local! {
    static HOOKS: RefCell<Vec<Hook>> = const { RefCell::new(Vec::new()) };
    static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
}

fn owner() -> bool {
    let state = runtime::state();
    state
        .me
        .as_ref()
        .is_some_and(|me| me.id == state.workspace.owner_id)
}

pub(super) fn open() {
    if !owner() {
        return;
    }
    PENDING.with(|pending| pending.borrow_mut().take());
    let id = show(
        "連携（Webhook）",
        r#"<div id="hooks-body"><p class="muted" role="status">読み込み中…</p></div>"#,
        "",
    );
    spawn_local(async move {
        match api::get::<Vec<Hook>>("/hooks").await {
            Ok(hooks) if current(id) => render(&hooks),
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

fn render(hooks: &[Hook]) {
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
    dom::set_html(
        "hooks-body",
        &format!(
            r#"<p class="dialog-lead">問い合わせフォームなどの通知を、1つのチャンネルへつなぎます。秘密は作成したときと作り直したときだけ表示します。</p>{list}{form}"#
        ),
    );
    focus_first();
}

fn show_secret(id: i64, secret: &str) {
    let origin = dom::window().location().origin().unwrap_or_default();
    let curl = format!(
        "curl -sS \\\n  -H \"Authorization: Bearer {secret}\" \\\n  {origin}/api/hooks/{id}/messages \\\n  --json '{{\"text\":\"こんにちは\",\"client_id\":\"notice-1\"}}'"
    );
    dom::set_html(
        "hooks-body",
        &format!(
            r#"<p id="secret-warning" class="dialog-lead" tabindex="-1">この秘密は今だけ表示されます。閉じると二度と表示されません。</p><label class="field"><span>秘密</span><input id="hook-secret" readonly spellcheck="false" autocomplete="off" aria-describedby="secret-warning"></label><button type="button" id="copy-hook-secret" class="secondary">{}コピー</button><h3>送信例</h3><pre class="hook-example">{}</pre><button type="button" id="hooks-back" class="primary">一覧に戻る</button>"#,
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
    let created: Value = api::post(
        "/hooks",
        &json!({"name": val(data, "name").trim(), "channel_id": channel_id}),
    )
    .await?;
    if current(id) {
        let hook_id = created["id"].as_i64().unwrap_or(channel_id);
        let secret = created["secret"].as_str().unwrap_or_default();
        show_secret(hook_id, secret);
    }
    Ok(())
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
    PENDING.with(|pending| {
        *pending.borrow_mut() = Some(Pending { id, rotate, focus });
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
    spawn_local(async move {
        let path = format!(
            "/hooks/{}/{}",
            pending.id,
            if pending.rotate { "rotate" } else { "revoke" }
        );
        match api::post::<Value>(&path, &json!({})).await {
            Ok(body) if current(id) && pending.rotate => {
                show_secret(pending.id, body["secret"].as_str().unwrap_or_default());
            }
            Ok(_) if current(id) => {
                runtime::notify("連携を失効しました。");
                open();
            }
            Err(err) if current(id) => {
                restore(pending);
                error(&err.message);
            }
            _ => {}
        }
    });
}

pub(super) fn copy_secret() {
    if let Some(input) =
        dom::get("hook-secret").and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
    {
        super::sharing::copy(input.value());
    }
}
