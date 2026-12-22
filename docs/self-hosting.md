# Host your own sync server

Nitebox uses its free server (api.nitebox.app) by default. You can run your
own instead: it's the same open-source server, and your synced data is
end-to-end encrypted either way. Also on the website: https://nitebox.app/self-host

## What you need

- A machine that stays on (home server, NAS, Raspberry Pi 4/5 or a VPS) with Docker.
- Optional: a free [TMDB API key](https://www.themoviedb.org/settings/api) for the built-in movie and series catalog.

## 1. Start the server

```sh
mkdir nitebox-sync && cd nitebox-sync
curl -O https://raw.githubusercontent.com/howdydev/nitebox/main/selfhost/docker-compose.yml
curl -o .env https://raw.githubusercontent.com/howdydev/nitebox/main/selfhost/.env.example
```

Open `.env`, set `POSTGRES_PASSWORD` and (recommended) `NITEBOX_ACCESS_CODE`, then:

```sh
docker compose up -d
```

`http://<server address>:8080/healthz` should say `ok`.

## 2. Connect Nitebox

- **First launch:** choose **Use my own server**.
- **Already set up:** Settings > Accounts > **Sync server** (sign out of cloud sync first).

Type the address with its port, for example `http://192.168.1.20:8080` or
`https://sync.example.com`, then the access code. Then create an account on
your server. Set the same server on your other devices (TV too) and sign in
with the same account.

## Settings (`.env`)

| Setting | What it does |
| --- | --- |
| `POSTGRES_PASSWORD` | Database password. Required. |
| `NITEBOX_ACCESS_CODE` | Only apps with this code can use the server. |
| `NITEBOX_SIGNUPS` | `open` (default) or `closed` to stop new accounts. |
| `PORT` | Port on the machine (default 8080). |
| `TMDB_API_KEY` | Turns on the built-in catalog, and TMDB reviews. |
| `TRAKT_CLIENT_ID` | Adds Trakt comments to the reviews. The Client ID of your own Trakt app. |
| `RESEND_API_KEY`, `MAIL_FROM` | Email password reset codes through [Resend](https://resend.com). Without them, codes show in `docker compose logs nitebox`. |

## Outside your home

Put the server behind HTTPS (Caddy, Nginx Proxy Manager, Cloudflare Tunnel or
Tailscale), set an access code, and close sign-ups once your accounts exist.

## Update and back up

```sh
docker compose pull && docker compose up -d
docker compose exec db pg_dump -U nitebox nitebox > nitebox-backup.sql
```

## Without Docker

Build `crates/sync-server` with `cargo build --release` and run `nitebox-sync`
with `DATABASE_URL` pointing at Postgres 14 or newer. The settings above are
environment variables.
