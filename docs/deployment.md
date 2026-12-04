# Running Rill Chat in production

One Linux host runs one container and one SQLite database. Releases include native images for x86-64 and ARM64. Workspace creation defaults to open. Membership in an existing workspace requires its owner's invitation.

## Prepare the host and the package

Set up Docker Engine, Bash, `flock`, `curl` and SSH on port 22. The deployment account needs a writable home directory and permission to use Docker. Dedicate this credential to the production host. The app listens on host loopback port 3847. This Caddyfile terminates HTTPS, preserves the original `Host` header and streams SSE responses.

```caddyfile
chat.example.org {
    reverse_proxy 127.0.0.1:3847 {
        flush_interval -1
    }
}
```

Replace the domain with your own and point it at this host. The production session cookie requires HTTPS. Allow enough disk space for the database and backup archives.

Enable GitHub Actions and the workflow's package, attestation and release permissions. To offer anonymous pulls, set the GHCR package visibility to public after its first publication. For a private package, configure a read-only registry credential for the deployment account on the host.

## Create the first workspace before opening the proxy

For a closed host, keep the public proxy offline and configure `RILL_SIGNUP=closed` in the serving process. The following one-shot command uses the release binary and a password supplied on one line by a secret manager or a protected file.

```sh
export RILL_ENV=production RILL_SIGNUP=closed RILL_DB=/var/lib/rill/rill.sqlite3
rill-chat init-workspace --workspace Studio --name Alice --handle alice < /path/to/private/password
rill-chat
```

The command reads one line from non-interactive stdin unless a secret manager supplies `RILL_INIT_PASSWORD`. Scope that variable to the one-shot command. On an empty installation the command creates the owner and initial channels. Sign in with that handle and password. Closing signup preserves login and invitation-based joins.

For containers, set `image` to the verified image digest and initialize the same data volume the server will mount.

```sh
docker run --rm -i --network none -v rill-production-data:/data -e RILL_SIGNUP=closed "$image" \
  init-workspace --workspace Studio --name Alice --handle alice < /path/to/private/password
```

Pass `-e RILL_SIGNUP=closed` on every launch of the serving container. A production start without it logs a warning that any visitor can create a workspace. The bundled promotion script starts containers with the default open profile. For a closed installation, include the closed setting in its launch command before using the workflow. Enable public HTTPS after the following check succeeds on the host.

```sh
test "$(curl -sS -o /dev/null -w '%{http_code}' --json '{}' http://127.0.0.1:3847/api/auth/create)" = 403
```

## Promote a release

Create the GitHub environment `production`. Restrict deployments to the `main` branch, select a required reviewer and configure the following environment settings.

| Setting | Value |
| --- | --- |
| Variable `PROD_HOST` | SSH hostname or IPv4 address |
| Variable `PROD_USER` | Deployment account on that host |
| Secret `PROD_SSH_KEY` | Deployment key paired with the public key installed on the host |
| Secret `PROD_KNOWN_HOSTS` | Full OpenSSH known-hosts line for `PROD_HOST`, verified through the host console or another trusted channel |

Run `gh workflow run deploy.yml --ref main -f version=v0.1.0` with a published version. GitHub verifies the source tag, its main ancestry and the release workflow's signed container digest. Read the verified digest in the first job's summary, then approve the pending environment deployment.

The host pulls the exact digest, stops the old container, archives its data, starts the new version on the same volume and probes `/healthz`. Clients briefly reconnect during replacement. A second deployment of the same healthy digest does nothing. Compose stores local messages in `rill-development_development-data`. Production uses `rill-production-data`.

## Roll back or recover data

For a compatible database schema, promote a previously published version using the same workflow. A failed cutover attempts to restart the previous container against the existing volume. If the new code changed the schema incompatibly, restore a pre-upgrade backup with its matching earlier version.

Rill v0.4 migrates schema 1 or 2 to schema 3 on first start. Existing accounts, sessions, conversation IDs and send retries carry forward. To return to v0.3, restore its pre-upgrade backup into a separate volume. Keep the v0.4 volume for messages written after the upgrade.

The rollout saves a cold archive in the `rill-production-backups` Docker volume before each upgrade. Set a retention policy and copy backups to encrypted off-host storage. To make an additional snapshot, run the following on the host while a deployment is idle. It restarts the app when archiving finishes.

```bash
(
  set -eu
  umask 077
  image=$(docker inspect --format '{{.Config.Image}}' rill-production)
  archive="rill-$(date -u +%Y%m%dT%H%M%SZ).tar.gz"
  docker stop rill-production
  trap 'docker start rill-production >/dev/null' EXIT
  docker run --rm --network none --read-only --user 0 \
    --mount type=volume,src=rill-production-data,dst=/data,readonly \
    --entrypoint tar "$image" -C /data -czf - . > "$archive.partial"
  tar -tzf "$archive.partial" >/dev/null
  mv "$archive.partial" "$archive"
)
```

Restore to a fresh host with an empty production data volume. Download the matching release's verified `rill-image.json` and copy the archive to this host. Extraction as root preserves the app's numeric file owner, UID 10001.

```bash
image=$(jq -er '.image + "@" + .digest' rill-image.json)
archive=/path/to/backup.tar.gz
docker volume create rill-production-data
docker run --rm -i --network none --read-only --user 0 \
  --mount type=volume,src=rill-production-data,dst=/restore \
  --entrypoint sh "$image" -ec \
  'test -z "$(ls -A /restore)" && tar -C /restore -xzf -' < "$archive"
```

Promote the matching release to the recovery host, sign in and check messages before switching traffic. Backups include private conversations and account data.
