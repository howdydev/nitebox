use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum DebridError {
    /// Missing, wrong, revoked or expired credentials.
    #[error("not authenticated")]
    Unauthenticated,
    /// The account works but has no premium subscription.
    #[error("account is not premium")]
    NotPremium,
    /// The provider does not have this torrent ready.
    #[error("not cached on provider")]
    NotCached,
    /// The torrent was added but is still downloading on the provider.
    #[error("torrent not ready yet")]
    NotReady { progress: Option<f32> },
    /// Nothing in the torrent looks playable, or the wanted file is missing.
    #[error("no playable file in torrent")]
    NoPlayableFile,
    /// The provider refuses to serve this item.
    #[error("refused by provider: {0}")]
    Blocked(String),
    #[error("rate limited by provider")]
    RateLimited { retry_after: Option<Duration> },
    /// A sign-in flow is waiting for the user to approve it.
    #[error("waiting for the user to authorize")]
    AuthorizationPending,
    /// A sign-in code expired before the user approved it.
    #[error("authorization code expired")]
    AuthorizationExpired,
    #[error("invalid info hash: {0}")]
    InvalidHash(String),
    /// Any other error the provider reported.
    #[error("provider error{}: {message}", code.as_deref().map(|c| format!(" {c}")).unwrap_or_default())]
    Provider {
        code: Option<String>,
        message: String,
    },
    /// Network or HTTP transport failure.
    #[error("http error: {0}")]
    Http(String),
    /// The provider answered with something we could not parse.
    #[error("unexpected response: {0}")]
    Decode(String),
}

impl DebridError {
    pub(crate) fn provider(code: impl Into<Option<String>>, message: impl Into<String>) -> Self {
        DebridError::Provider {
            code: code.into(),
            message: message.into(),
        }
    }

    /// Worth retrying later without changing anything.
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            DebridError::RateLimited { .. } | DebridError::Http(_) | DebridError::NotReady { .. }
        )
    }
}

impl From<reqwest::Error> for DebridError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_decode() {
            DebridError::Decode(e.to_string())
        } else {
            DebridError::Http(e.to_string())
        }
    }
}
