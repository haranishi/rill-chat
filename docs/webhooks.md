# Incoming webhooks

A workspace owner can give a job permission to post plain text to one regular channel. Each hook has its own bot author. Members can read and search its posts as soon as they are committed.

## Create a hook and post a message

Use HTTPS, an owner session cookie jar, and a channel ID from `GET /api/state`. These shell examples use curl and jq. Creation and rotation each reveal the new `rwh_` secret once. Capture it in a private directory and install the header file in the sending job's secret store.

```sh
base=https://chat.example.org
owner_jar=/path/to/private/owner.cookies
umask 077
hook_dir=$(mktemp -d)
curl -fsS --cookie "$owner_jar" "$base/api/hooks" \
  --json '{"name":"Daily report","channel_id":1}' > "$hook_dir/created.json"
hook_id=$(jq -er '.id' "$hook_dir/created.json")
jq -er '"Authorization: Bearer " + .secret' "$hook_dir/created.json" > "$hook_dir/header"
rm "$hook_dir/created.json"
```

The sender needs the hook ID and header file. Keep the owner cookie with the owner.

```sh
curl -sS --header "@$hook_dir/header" "$base/api/hooks/$hook_id/messages" \
  --json '{"text":"The daily report is ready.","client_id":"report-2042-06-01"}'
```

A new post returns HTTP 201 and `{"ok":true,"message_id":42,"duplicate":false}`. For a retry after a timeout, send the same text and client ID. HTTP 200 with the same message ID and `duplicate:true` confirms the earlier commit. Omitting the key creates a separate message on each successful request. A client ID is 1–128 printable ASCII bytes without spaces. Text accepts 1–4,000 characters including line breaks and tabs, and must contain some non-whitespace text. The JSON body limit is 64 KiB.

## Manage credentials

`GET /api/hooks` lists the owner's hooks, including revoked ones, their channel IDs and their last successful use in Unix milliseconds. The timestamp starts at null and advances at most once per minute. Each workspace can have 20 active hooks.

To rotate, pause the sender, call the rotation endpoint, and install the replacement header. The previous key expires as soon as rotation commits. Retry pending posts with their original client IDs. If the rotation response is lost, rotate again. To retire a sender, revoke its hook and remove its stored credential. Existing posts keep their bot author.

```sh
curl -fsS --cookie "$owner_jar" --json '{}' \
  "$base/api/hooks/$hook_id/rotate" > "$hook_dir/rotated.json"
jq -er '"Authorization: Bearer " + .secret' "$hook_dir/rotated.json" > "$hook_dir/new-header" &&
  mv "$hook_dir/new-header" "$hook_dir/header" && rm "$hook_dir/rotated.json"
```

Run revocation when the integration is retired.

```sh
curl -fsS --cookie "$owner_jar" --json '{}' "$base/api/hooks/$hook_id/revoke"
```

## Responses

| HTTP | Meaning and action |
| --- | --- |
| 400 | Malformed JSON or invalid text, name or client ID. Correct the request. |
| 401 | Ingest credentials failed verification. Check the configured ID and current secret, and send exactly one `Authorization: Bearer` header. Management requires a valid session. |
| 403 | Management requires the workspace owner. Cross-site writes are rejected. |
| 404 | The management target is unavailable, in another workspace, or a DM. A revoked hook cannot rotate. |
| 409 | A retry key already identifies different content, or the workspace has 20 active hooks. |
| 413 / 415 / 422 | Reduce the body to 64 KiB, send `application/json`, and check field types and required fields, respectively. |
| 429 | Burst capacity is 10 posts per hook and recovers by one post every two seconds. Wait the seconds in `Retry-After` before retrying. |
| 500 | The server could not confirm the write. Retry with the original client ID after service recovers. |

## Threat model and access logs

Anyone holding the bearer secret can send text into the bound channel until rotation or revocation. All workspace members can read that text. The bot has no login, reading or DM access. The service stores only a SHA-256 digest of the random 256-bit secret. Unknown IDs, incorrect secrets and revoked hooks receive the same authentication error. The 10-post burst limit counts only requests that pass authentication, so apply per-address request limits in the reverse proxy or CDN in front of `/api/hooks/*/messages`. A database backup predating a rotation or revocation can restore an older credential. Rotate or revoke affected hooks before exposing a restored server.

Keep secrets out of URLs, command arguments, shell traces, source control and CI output. Restrict secret files and owner cookies to the accounts that need them. Disable header and request/response body capture in proxies and tracing services. For Caddy access logs, add the following inside the site's HTTPS block.

```caddyfile
log
@ingest path_regexp hook ^/api/hooks/[^/]+/messages$
log_skip @ingest
```
