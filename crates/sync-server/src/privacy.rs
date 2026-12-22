//! The privacy page: `GET /privacy` (and `/` for a bare visit).
//!
//! Plain English, no legal overclaiming. Keep it in step with what the
//! server actually stores (see migrations/ and api.rs).

use axum::Router;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;

use crate::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/privacy", get(page))
        .route("/", get(page))
}

async fn page() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        PAGE,
    )
}

const PAGE: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Nitebox privacy</title>
<style>
  :root { color-scheme: dark; }
  body { margin: 0; background: #141312; color: #ece6dc; font: 17px/1.6 system-ui, -apple-system, "Segoe UI", sans-serif; }
  main { max-width: 720px; margin: 0 auto; padding: 48px 24px 72px; }
  h1 { font-size: 2rem; margin: 0 0 4px; letter-spacing: 0.02em; }
  h2 { font-size: 1.2rem; margin: 36px 0 8px; color: #f4c77a; }
  p, li { color: #d6cfc4; }
  ul { padding-left: 1.2em; }
  li { margin: 6px 0; }
  .muted { color: #9c958a; font-size: 0.95rem; }
  a { color: #f4c77a; }
  strong { color: #ece6dc; }
</style>
</head>
<body>
<main>
<h1>Nitebox privacy</h1>
<p class="muted">Last updated 22 December 2026</p>

<p>Nitebox is a free, open-source media app made by one developer as a hobby project. This page explains, in plain terms, what the optional Nitebox cloud sync service stores and how to delete it. The app's source code, including this server, is public on <a href="https://github.com/howdydev/nitebox">GitHub</a>, so you can check everything said here.</p>

<h2>If you don't sign in</h2>
<p>Guest mode is the default. In Guest mode Nitebox sends nothing to our server about you. Your library, watch progress, settings, add-ons and sign-ins stay on your device.</p>

<h2>What the sync server stores when you have an account</h2>
<ul>
  <li><strong>Your email address.</strong> It is your sign-in name and is used only to send password reset codes. We don't check it at sign-up, don't send newsletters and don't share it.</li>
  <li><strong>A hash of a key made from your password.</strong> Your password never leaves your device. The app turns it into a key on your device, and the server stores only a salted hash of that key, so it can check your sign-in.</li>
  <li><strong>Your signed-in devices.</strong> The device name (for example your computer's name), when it was added and when it was last seen, plus a public key used to sign in a TV.</li>
  <li><strong>Your synced data, end-to-end encrypted.</strong> Library, watch progress, settings, add-ons and (only if you turn on "Sync sign-ins") your service sign-ins are encrypted on your device before upload. The key never reaches the server, so we can't read this data. That is also why we can't recover it if you lose both your password and your recovery key.</li>
  <li><strong>Short-lived security records.</strong> Password reset codes and TV sign-in codes are stored hashed and expire after a few minutes. To slow down guessing, the server keeps a count of wrong TV codes per IP address for about 10 minutes, then deletes it.</li>
</ul>

<h2>The built-in catalog and reviews</h2>
<p>The server fetches movie and series information from <a href="https://www.themoviedb.org/">TMDB</a> and public reviews from TMDB and <a href="https://trakt.tv/">Trakt</a>, and caches them. The cache holds only this public data, nothing about you, and the server doesn't attach your account to these requests. Posters and pictures load straight from TMDB's image servers, so TMDB sees your IP address when they load. This product uses the TMDB API but is not endorsed or certified by TMDB.</p>

<h2>Services we use</h2>
<ul>
  <li><strong>Railway</strong> hosts the server and its database. Like most hosts, it keeps short technical logs (such as request IP addresses) for a limited time under its own policy.</li>
  <li><strong>Resend</strong> sends password reset emails, so it sees your email address and the email it sends.</li>
  <li><strong>Cloudflare</strong> runs DNS for nitebox.app.</li>
</ul>
<p>We don't use analytics, advertising or tracking, and we don't sell or share your data.</p>

<h2>Things that don't go through us</h2>
<p>Add-ons, debrid services, Trakt, subtitle sites and any other service you connect in Nitebox talk to your device directly, under their own privacy policies. App update checks go to GitHub. Crash reports stay on your device unless you choose to send one. If you turn on Send crash reports, new crash details (no name, email or file names) go to Sentry. If you press Send on a crash report, the server stores that report's text with your IP address (only to limit how many reports one address can send) for 30 days, and anyone with its 8-character code can read the text, but not the address.</p>

<h2>How long we keep it</h2>
<p>Your account data stays until you delete your account. Signing out of a device removes that device from the list. Expired codes are cleared automatically.</p>

<h2>Delete your account</h2>
<p>In Nitebox, open <strong>Settings &gt; Accounts &gt; Cloud sync</strong> and choose <strong>Delete my account</strong>. This deletes your email, devices and all synced data from the server straight away, and signs you out. Everything already on your devices stays there, in Guest mode. Database backups kept by our host may hold a copy for a short time until they roll over.</p>

<h2>Your rights and contact</h2>
<p>Under data protection laws such as the GDPR, you can ask to see, correct or delete your data, or object to how it's used. Most of this you can do yourself in the app. For anything else, or a question about this page, email <a href="mailto:privacy@nitebox.app">privacy@nitebox.app</a>. If you're unhappy with the answer, you can complain to your local data protection authority.</p>

<h2>Changes</h2>
<p>If what we store changes, we'll update this page and the date at the top.</p>
</main>
</body>
</html>
"#;
