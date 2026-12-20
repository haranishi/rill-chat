# Implementation and verification

Order matters: each task builds on the previous one. Tick a box only with evidence (a passing test, a measured number or a reproduced behavior).

- [x] 1. Schema v3 and migration. Fresh database, v1 → v3 and v2 → v3 all work; a failing migration rolls back; opening a newer version still fails. Tests include an upgrade that keeps sessions, messages and retry keys.
- [x] 2. Bot identity, hook storage, secret creation and verification (constant-time, uniform failure, dummy compare for unknown IDs). Unit tests cover format, hashing and comparison.
- [x] 3. Ingest endpoint with the shared send path, idempotency, uniform 401, rate limit and the 20-hook cap. Integration tests: delivery over SSE to channel members, Japanese search finds the post, duplicate retry, `client_id` conflict, wrong/unknown/revoked/rotated secret, 413/415/400, 429 with `Retry-After`, and a third account that is not in a DM sees nothing new.
- [x] 4. Management endpoints. Owner-only (a non-owner member gets 403), list never contains a secret, rotate invalidates the old secret at once, revoke keeps history, a DM cannot be a target.
- [x] 5. Bot isolation. A bot cannot sign in with any password, cannot be targeted by `POST /api/dms`, and appears with `kind: "bot"` in state. Closed signup (`RILL_SIGNUP=closed`) and `init-workspace` with tests, including refusing a second workspace and rejecting an unknown `RILL_SIGNUP` value.
- [x] 6. Browser client: BOT tag, DM picker filter, 連携 dialog (create, one-time secret with copy and example, rotate, revoke), keyboard and IME use, both palettes, 390/768/1440 px. Extend the Playwright suite (Chromium and WebKit) with this flow.
- [x] 7. Documentation: `docs/webhooks.md` (curl examples, error table, Caddy `log_skip`, threat model), protocol, README, design principles, deployment (closed signup and first workspace).
- [x] 8. Measurement: webhook POST to peer SSE event p50 and p95 with sample count, added next to the existing README table.
- [x] 9. Verification: `cargo fmt --all -- --check`, the three clippy invocations, `cargo test --locked --workspace`, `cargo build --release --locked`, the browser tests, the benchmark, and an upgrade run that starts the published v0.3.0 binary on a disposable database, adds data, then starts the new binary on the same file.
- [x] 10. Version 0.4.0 in `Cargo.toml` and `Cargo.lock`. The release pull request into `main` is a separate step.

## Server verification

All 32 workspace tests passed with `cargo test --locked --workspace` on macOS arm64 and Rust 1.99.0. Formatting, Clippy with warnings denied (server, Wasm client and appearance crate), and `cargo build --release --locked` passed offline. The digest and refill tests also passed in the release profile. The HTTP and SSE tests exercised the Axum router in process. The CLI tests invoked the compiled executable.

| Passing test | Behavior verified |
| --- | --- |
| `version_one_migration_preserves_content_and_rolls_back_incomplete_upgrades` | Failure in either migration leaves v1 intact. Successful migration preserves indexed history. |
| `schema_upgrade` | Fresh and v2 databases reach v3. An existing session, an edited message and its original retry key survive. The owner can create and use a hook after upgrade. A future schema is refused. |
| `secret_digest` | Each secret encodes 32 random bytes. Digest differences at any of 64 positions are rejected. The fold visits every byte after an initial mismatch. |
| `refill` | A burst of ten exhausts the bucket. One token returns every two seconds. Revocation and subsequent traffic reclaim old entries. |
| `delivery` | Concurrent retries produce one committed post and one SSE event. Japanese search, generated retry keys, conflicts, DM privacy and workspace isolation hold. |
| `commit_order` | A failed commit leaves history and last use untouched and emits no message. |
| `lifecycle` | Only creation and rotation reveal the key. Wrong, missing, rotated and revoked credentials get identical 401 bodies. Revocation preserves authorship. |
| `ownership` | Management requires an owner session. Foreign channels and DMs are rejected. Concurrent creates respect the 20-hook cap. |
| `bot_isolation` | State identifies the bot. Its handle, password sentinel, login denial, DM exclusion and read restrictions are checked. A session row that points at a bot is refused. |
| `post_limits` | Text and request limits, content type, cross-site checks, last-use throttling, independent buckets and 429 with `Retry-After`. |
| `authorization_header_count` | Two `Authorization` headers get the same 401 as a wrong key, whichever one carries the real key, and post nothing. One valid header posts. |
| `closed_signup` | Creating a workspace returns 403. An existing owner can still invite a member. |
| `first_workspace` | The CLI reads one password line and creates one owner and three channels. The owner can sign in. |
| `init_rollback` | Refusing initialization preserves an existing v2 database byte for byte. |
| `init_race` | Two concurrent initializations create exactly one workspace. |
| `open_signup_warning` | A production start with signup open logs a warning. Closed signup and development starts stay quiet. |
| `startup_options` | An unknown signup policy and invalid account details fail. Initialization accepts the environment password. |

A standalone check, `existing_client_decodes_member_kinds`, decoded member and bot state with the v0.3 Rust client model. Two one-off repository checks also passed. `test_documented_routes_and_examples` checked the route names, relative links, shell syntax, document lengths and Docker entrypoint. `test_only_server_version_changes` compared both Cargo files with the previous lockfile.

The documented CLI command ran successfully. An additional HTTP smoke test stopped at loopback bind because the sandbox denied the socket. Live proxy behavior (the Caddy `log_skip` rule) remains unverified; the browser, latency and upgrade checks follow below.

## Browser, benchmark and upgrade verification

| Check | Result |
| --- | --- |
| `node tests/browser.mjs` on the release build | Passed in Chromium 159 and WebKit. The webhook flow covers the owner-only menu, creation with a one-time secret and a `curl` example, copying, delivery to a second session with the BOT tag, a DM picker without bots, rotation and revocation behind one confirmation at a time, refusal of stale and revoked secrets, a reply that arrives after the dialog was closed, a drag that ends on the backdrop, a failed change that reloads the list, a dropped network, the secret's absence from the page after closing, IME Enter, focus return, and both palettes at 390, 768 and 1440 px without horizontal overflow. |
| BOT tag contrast | Computed from the stylesheet variables: 6.4:1 in the light palette and 7.7:1 in the dim palette. The suite asserts at least 4.5:1 in both. |
| `node tests/bench-webhook.mjs` | A webhook POST reaches a peer's SSE event in 0.32 / 0.51 ms (p50 / p95), the median of five runs. A regular post measured 0.34 / 0.54 ms and v0.3 0.34 / 0.52 ms in the same session. |
| Upgrade from v0.3.0 | A disposable database made by the published v0.3.0 build was opened by v0.4. Sessions, channel and thread messages, a reaction, a saved item, an edit and a DM carried forward unchanged. Japanese search and an old retry key still worked, and a hook created after the upgrade delivered. v0.3.0 refuses the upgraded database with `Unsupported database schema version 3`. The check was scripted outside this repository. |

## Independent review

### Server

A second engine reviewed commit `2c1dfd8` read-only and found no critical issue. Its five findings were handled as follows.

| Finding | Decision |
| --- | --- |
| WAL mode is switched on before the schema version check, so a database of an unsupported version becomes WAL even though the open is refused. | Left as is. The order is unchanged since v0.3, every database this server creates is already WAL, and the refusal leaves the data intact. |
| Unauthenticated requests take the database lock for a short transaction that is rolled back, and an invalid payload with a valid key is not counted by the burst limit. | Left as is. That transaction is what serializes rotation, revocation and posting. `docs/webhooks.md` now asks for per-address request limits in the proxy or CDN. |
| Only the first of several `Authorization` headers was read. | Fixed. Anything other than exactly one header gets the uniform 401. Test: `authorization_header_count`. |
| `RILL_SIGNUP` defaults to open, and a 129-character password made of 4-byte characters stops with a UTF-8 error instead of the length message. | The default stays open so that a v0.3 installation behaves the same after the upgrade. A production start without `closed` now logs a warning (`open_signup_warning`). The long password is still refused, so only the message differs. |
| Negative cases were missing. | Added the bot session row and the two-header request. |

### Browser client

A second engine reviewed commit `0e73609` read-only: one critical, five important and three minor findings. The fix commit handles all of them except one, which stays on purpose.

| Finding | Decision |
| --- | --- |
| The one-time secret could be lost unseen: closing while a create or rotate request ran dropped the reply, selecting the secret and releasing outside the dialog closed it, and another row could run mid-request and overwrite the screen. | Fixed. A reply with a secret is always shown, reopening the dialog if needed. The backdrop closes only when the press began on it. The rows are `inert` while a request runs. |
| A refused clipboard replaced the secret screen with a copy dialog and lost the curl example. | Fixed. The screen stays, the secret is selected and a line asks for a manual copy. |
| The toast is outside the modal, so the backdrop hides it and screen readers skip it. | Fixed. Messages sit at the top of the dialog with `role="alert"` or `"status"` and take the focus. |
| Closing with a confirmation open left it behind and the next dialog's Escape was swallowed. The list stayed in memory. | Fixed. Closing clears both. |
| A failed rotate or revoke kept a stale list. Errors showed only inside the create form. | Fixed. The list loads again and the reason shows at the top. |
| The IME and residue checks could not fail, and error cases were untested. | Fixed. See the mutation table. |
| Minor: disabled buttons looked live, touch targets under 44 px, an unquoted curl URL, a missing id falling back to the channel id, owner and BOT-tag code in several places. | Fixed. |
| Escape or a click outside loses a secret that was shown but not copied. | Left as is. The first line says so, and rotation is one click. |

Each change below was made to the client on purpose and the browser test had to fail. One slipped through at first (the dialog body kept after closing), so the test now closes the dialog while the secret is on screen and searches the page, input values, cookies, storage and URL.

| Change | Failure |
| --- | --- |
| Close on every backdrop click | "A drag that ends on the backdrop must not close the dialog" |
| Show a secret only if the dialog is still open | The late secret never appears (timeout) |
| Keep the open question when the dialog closes | Escape on the next dialog does nothing (timeout) |
| Do not make the list inert | "The rows ignore clicks while a request runs" |
| Remove the IME Enter guard | "Enter while composing must be cancelled" |
| Keep the dialog body after closing | "Closing the dialog must empty its body" |
| Do not reload after a failed change | The message never appears (timeout) |
| Leave the list busy after a failed create | "The list works again" |
