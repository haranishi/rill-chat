# Design: incoming webhooks

## User experience

| Layer | Decision |
| --- | --- |
| Strategy | Let a small team's tools talk into chat without lending them a person's password. |
| Scope | Per-channel incoming webhooks, bot authors, an owner dialog, closed signup and a first-workspace command. Reading, threads, mentions and Slack blocks stay out. |
| Structure | The owner opens the account menu and chooses 連携. A hook belongs to one channel; its bot is the author of everything it posts. |
| Skeleton | A list of hooks, a form (name and channel), then a one-time panel with the secret, a copy button and a curl example. Rotate and revoke sit on each row. |
| Surface | Existing light and dim palettes. A quiet BOT tag after the author name. A secret is never shown twice. |

### Dialog behavior

The secret is the only thing the screen cannot get back, so every rule below protects it.

- A reply that carries a secret is always shown. If the dialog was closed or replaced while the request ran, it opens again with the secret. The alternative, dropping the reply because the dialog is gone, leaves a live hook that nobody holds the key to.
- The backdrop closes the dialog only when the press began on it. Selecting the secret and releasing outside the dialog is a drag, not a click outside.
- While a request runs, the rows ignore input (`inert`), so a second answer cannot replace the first.
- When the browser refuses the clipboard, the screen stays, the secret is selected and a line says to copy it by hand. A separate copy dialog would replace the screen and lose the curl example.
- Messages sit inside the dialog and take the focus. The toast lives outside the modal, so it is hidden by the backdrop and never read out.
- Closing the dialog forgets the list and any open question. A failed rotation or revocation loads the list again and says why at the top, because the row on screen may be out of date.

## Data (schema v3)

- `users.kind TEXT NOT NULL DEFAULT 'member'` with `'member'` or `'bot'`. A bot's `password_hash` holds a sentinel that Argon2 verification can never accept, and `login` also rejects `kind='bot'` explicitly. Bot handles are generated (`bot-` plus 8 lowercase hex digits) so they satisfy the handle rules.
- `webhooks(id, workspace_id, channel_id, bot_user_id, name, secret_hash, created_at, last_used_at, revoked_at)`. `channel_id` must be a channel of the same workspace and not a DM.
- Migration `schema_v3.sql` runs in the same immediate transaction as the existing steps and sets `PRAGMA user_version=3`. A v1 database steps through v2 then v3. Opening a database with a newer version still fails.

## Secrets

`rwh_` followed by 43 base64url characters (32 random bytes). Only the SHA-256 hex digest is stored; random 256-bit values need no slow hash. Verification compares fixed-length digests with a constant-time fold. A missing hook performs the same hash and compare against a dummy so timing does not reveal which hook IDs exist. Rotation replaces the digest in one statement. Revocation sets `revoked_at` and keeps the bot user so old messages keep their author.

## HTTP

Management uses the session cookie and is owner-only:

| Method and path | Payload | Response |
| --- | --- | --- |
| GET /api/hooks | | hooks (id, name, channel_id, created_at, last_used_at, revoked) with no secret |
| POST /api/hooks | name, channel_id | the hook plus `secret` once |
| POST /api/hooks/{id}/rotate | {} | `secret` once |
| POST /api/hooks/{id}/revoke | {} | the hook |

Ingest has no cookie: `POST /api/hooks/{id}/messages` with `Authorization: Bearer <secret>` and JSON `{text, client_id?}`. It shares the member send path's validation and insert (extract one function), uses the bot as the author, and publishes the same `Update::message` after commit. A new message returns 201 `{ok, message_id, duplicate:false}`; a retry of identical content returns 200 with `duplicate:true`; the same `client_id` with other text returns 409. Without `client_id` the server generates one. Unknown hook, wrong secret and revoked hook all return the same 401 body. The JSON content type, cross-site rejection and 64 KiB limit of the existing API layer apply.

The secret travels in a header, not in the path, so reverse-proxy access logs and browser history do not keep it. The `last_used_at` column is updated at most once a minute per hook.

## Limits

An in-memory token bucket per hook allows a burst of 10 and 30 posts a minute, then answers 429 with `Retry-After`. A workspace may have at most 20 active hooks. Memory use is bounded by the hook count.

## Visibility

`GET /api/state` members carry `kind`. The browser hides bots from the direct-message picker and shows a BOT tag in bylines and the member list. The server rejects a DM with a bot.

## Signup and first workspace

`RILL_SIGNUP` is `open` (default) or `closed`; any other value stops startup like `RILL_ENV` does. In closed mode `POST /api/auth/create` returns 403 with a Japanese JSON error. `rill-chat init-workspace --workspace <name> --name <display name> --handle <handle>` reads the password from `RILL_INIT_PASSWORD` or, when stdin is not a terminal, from one line of stdin. It applies the same validation and Argon2 hashing as registration, prints the workspace and handle, and refuses if a workspace already exists. The container entrypoint passes sub-commands through to the binary. No new crates: reuse `sha2`, `rand`, `base64` and `hex`.

## Risks

- Anyone who can read the channel reads what hooks post, so invite only people allowed to see it.
- A leaked secret can post spam into one channel until it is revoked; the rate limit bounds the damage and the owner dialog revokes in one click.
- Reverse-proxy logs should still skip the ingest path (documented Caddy `log_skip`).
- First-run exposure: initialize the workspace before the public proxy is reachable, or close signup first.
