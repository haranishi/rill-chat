use super::{FEEDBACK, current, generation, show};
use crate::{
    api, dom, runtime,
    view::{day_label, icon, time_label},
};
use js_sys::{Array, Promise, Reflect};
use serde::Deserialize;
use serde_json::json;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Clipboard, HtmlInputElement, HtmlTextAreaElement, ShareData};

pub(super) const SOURCE: &str = "https://github.com/haranishi/rill-chat";
const DESCRIPTION: &str = "Rill — Rust 製のオープンソース・チームチャット";

#[derive(Deserialize)]
struct Invite {
    code: String,
    expires_at: i64,
}

pub(super) fn invite() {
    show(
        "メンバーを招待",
        &format!(
            r#"<p class="dialog-lead">招待コードを発行し、参加してほしい人にこのサイトのアドレスと一緒に渡してください。有効期間は24時間です。</p><form id="invite-form">{FEEDBACK}<button type="submit" id="make-invite" class="primary">{}招待コードを発行</button></form><div id="invite-result"></div>"#,
            icon("key")
        ),
        "",
    );
}

pub(super) async fn issue_invite(id: u64) -> Result<(), api::Error> {
    let invite: Invite = api::post("/invites", &json!({})).await?;
    if current(id) {
        dom::hidden("invite-form", true);
        dom::set_html(
            "invite-result",
            &format!(
                r#"<label class="field"><span>招待コード</span><input id="invite-code" readonly></label><p class="muted">有効期限 {} {}</p><button class="primary" id="copy-invite">{}コードをコピー</button>"#,
                day_label(invite.expires_at),
                time_label(invite.expires_at),
                icon("copy")
            ),
        );
        if let Some(el) =
            dom::get("invite-code").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        {
            el.set_value(&invite.code);
        }
        dom::focus("invite-code");
    }
    Ok(())
}

pub(in crate::dialogs) fn copy(text: String) {
    let id = generation();
    spawn_local(async move {
        if write_clipboard(&text).await {
            runtime::notify("コピーしました");
            return;
        }
        if current(id) {
            show(
                "テキストをコピー",
                r#"<label class="field"><span>選択したテキストをコピーしてください。</span><textarea id="copy-value" readonly></textarea></label>"#,
                "",
            );
            if let Some(el) =
                dom::get("copy-value").and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok())
            {
                el.set_value(&text);
                let _ = el.focus();
                el.select();
            }
        }
    });
}

/// True when the browser accepted the text within a moment.
pub(in crate::dialogs) async fn write_clipboard(text: &str) -> bool {
    let clipboard = Reflect::get(&dom::window().navigator(), &JsValue::from_str("clipboard"))
        .ok()
        .and_then(|value| value.dyn_into::<Clipboard>().ok());
    match clipboard {
        Some(api) => clipboard_settles(&api, text).await,
        None => false,
    }
}

/// Clipboard writes can stay pending when the browser has no permission. Fall back instead of waiting.
async fn clipboard_settles(api: &Clipboard, text: &str) -> bool {
    let timeout = Promise::new(&mut |resolve, _| {
        let callback = Closure::once_into_js(move || {
            let _ = resolve.call1(&JsValue::NULL, &JsValue::from_str("timeout"));
        });
        let _ = dom::window()
            .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), 800);
    });
    let racers = Array::new();
    racers.push(&api.write_text(text));
    racers.push(&timeout);
    match JsFuture::from(Promise::race(racers.as_ref())).await {
        Ok(value) => value.as_string().as_deref() != Some("timeout"),
        Err(_) => false,
    }
}

pub(super) fn product() {
    let nav = dom::window().navigator();
    let native = if Reflect::get(&nav, &JsValue::from_str("share")).is_ok_and(|v| v.is_function()) {
        r#"<button id="native-share">端末で共有</button>"#
    } else {
        ""
    };
    let url: String = js_sys::encode_uri_component(SOURCE).into();
    let text: String = js_sys::encode_uri_component(DESCRIPTION).into();
    show(
        "Rill について",
        &format!(
            r#"<div class="product-intro"><img src="/mark.svg" alt="" width="48" height="48"><p>{DESCRIPTION}</p></div><a class="secondary" href="{SOURCE}" target="_blank" rel="noopener noreferrer">GitHub でソースを見る{}</a><h3>プロジェクトを共有</h3><div class="share-list"><a href="https://x.com/intent/post?text={text}&amp;url={url}" target="_blank" rel="noopener noreferrer">X</a><a href="https://social-plugins.line.me/lineit/share?url={url}" target="_blank" rel="noopener noreferrer">LINE</a><button id="copy-project">リンクをコピー</button>{native}</div>"#,
            icon("external")
        ),
        "",
    );
}

pub(super) fn share() {
    let data = ShareData::new();
    data.set_title(DESCRIPTION);
    data.set_url(SOURCE);
    let pending = dom::window().navigator().share_with_data(&data);
    spawn_local(async move {
        if let Err(err) = JsFuture::from(pending).await
            && Reflect::get(&err, &JsValue::from_str("name"))
                .ok()
                .and_then(|n| n.as_string())
                .as_deref()
                != Some("AbortError")
        {
            runtime::notify("共有できませんでした。リンクをコピーしてください。");
        }
    });
}
