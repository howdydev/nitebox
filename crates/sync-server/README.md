# nitebox-sync

The Nitebox cloud sync server. Accounts are email + password (the password is
stretched on the device and never sent; email is only for resets),
or, on a TV, a code approved from a signed-in device. Devices store **end-to-end
encrypted** blobs: library, settings, add-ons, sign-ins and wrapped keys.
The server can't read them, and it never stores or proxies media, links or
sources. Guest mode in the app never talks to it.

## Run it

Environment:

| Variable | |
|---|---|
| `DATABASE_URL` | Postgres connection string (required). Tables are created on start. |
| `PORT` | Listen port, default 8080. |
| `RESEND_API_KEY` | Optional. Sends password reset codes through Resend. Without it codes go to the log (testing only). |
| `MAIL_FROM` | Optional sender (default `Nitebox <no-reply@nitebox.app>`). Self-hosters set one on a domain they verified in Resend. |

Docker, from the repository root:

```
docker build -f crates/sync-server/Dockerfile -t nitebox-sync .
docker run -e DATABASE_URL=postgres://... -p 8080:8080 nitebox-sync
```

The hosted service runs on Railway using `railway.toml` at the repository root.

The API is described at the top of `src/api.rs`.
