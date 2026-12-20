# Incoming webhooks and a closed-signup server profile

An operator wants Rill to be the place where machine-generated notices land: a website's contact form posts a new inquiry into a channel, and a scheduled job posts a daily report. Today every write needs a member's password session, so such a sender would need a full member account, and a leaked password would expose every conversation, not just one channel.

1. A workspace owner can create an incoming webhook bound to one channel, with a display name. The service shows the secret exactly once. A program that knows the hook ID and the secret can post text to that one channel and can do nothing else.
2. A webhook post is stored and delivered like a member's message: durable before broadcast, live to channel members, searchable in Japanese, with the hook's bot identity shown as the author. A sender can retry with a client ID without creating a duplicate; reusing an ID for different text is a conflict.
3. Secrets are random, stored only as hashes, compared in constant time and never returned after creation. An unknown hook, a wrong secret and a revoked hook receive the same response. The owner can rotate a secret (the old one stops working immediately) and revoke a hook. Past messages stay and keep their author label.
4. A bot identity cannot sign in, cannot receive direct messages and cannot read anything. Member lists and message bylines label it as a bot.
5. A hook is rate-limited, the number of active hooks per workspace is bounded, and webhook text follows the same validation as member messages (1 to 4,000 characters, no control characters except line breaks and tabs, request body at most 64 KiB).
6. The owner manages hooks in the browser: create one, copy the secret once together with a ready-to-run example, see when each hook last posted, rotate and revoke. The dialog works with keyboard, Japanese labels, phone/tablet/desktop widths and both palettes.
7. An operator can close self-service workspace creation with `RILL_SIGNUP=closed` and create the first workspace from the command line with `rill-chat init-workspace`, so a public host never has a window in which a stranger can claim it. The default stays open and unchanged.
8. Upgrading a v0.3 database preserves accounts, messages, sessions and retry keys. A fresh database and an upgraded one behave the same, and the documented backup restores the previous version.
9. Measure webhook-post-to-peer-event latency the same way as the member path (sample count, p50 and p95, hardware) and keep it within the existing 100 ms p95 target.
10. Document the endpoint (examples and an error table), the reverse-proxy log advice for the ingest path and the threat model in `docs/webhooks.md`. Update the protocol, README feature list and design principles: webhooks move from candidate to shipped, while push notifications and mentions stay candidates.

## Not in scope

Reading through a hook, thread replies from hooks, Slack-style blocks or attachments, a per-message display-name override, outgoing webhooks, mentions, push notifications and file attachments.
