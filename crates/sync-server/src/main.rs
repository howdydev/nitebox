//! Nitebox cloud sync server.
//!
//! A small HTTP API that stores each account's end-to-end encrypted blobs
//! (library, settings, add-ons, sign-ins, wrapped keys). Devices encrypt
//! and merge on their side, so the server never sees what is inside, and
//! it never stores or proxies any media, links or sources.
//!
//! Accounts are email + password (no email verification; the email is only
//! for password resets), or a device code (for TVs) approved from a device
//! that is already signed in.
//!
//! Configuration (environment):
//! - `DATABASE_URL` (required): Postgres.
//! - `PORT` (default 8080).
//! - `RESEND_API_KEY` (optional): send password reset codes by email through
//!   Resend. Without it, codes are written to the log (for testing only).
//! - `MAIL_FROM` (optional, default `Nitebox <no-reply@nitebox.app>`): the
//!   sender; its domain must be verified in Resend.
//! - `TMDB_API_KEY` (optional): turns on the built-in Nitebox catalog
//!   (`/tmdb/...`, see `tmdb.rs`).
//!
//! The same binary is used for the hosted service and for self-hosting.

mod api;
mod mail;
mod privacy;
mod tmdb;

use std::sync::Arc;

use anyhow::Context;
use sqlx::postgres::PgPoolOptions;

#[derive(Clone)]
pub struct AppState {
    pub db: sqlx::PgPool,
    pub mail: Arc<mail::Mailer>,
    pub tmdb: Arc<tmdb::Tmdb>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,sqlx=warn".into()),
        )
        .init();

    let url = std::env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
    let db = PgPoolOptions::new()
        .max_connections(10)
        .connect(&url)
        .await
        .context("connecting to Postgres")?;
    sqlx::migrate!("./migrations")
        .run(&db)
        .await
        .context("running migrations")?;

    let state = AppState {
        db: db.clone(),
        mail: Arc::new(mail::Mailer::from_env()),
        tmdb: Arc::new(tmdb::Tmdb::from_env()),
    };
    tokio::spawn(api::cleanup_loop(db));

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!(port, "nitebox-sync listening");
    axum::serve(listener, api::router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
