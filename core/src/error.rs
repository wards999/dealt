use serde::Serialize;

pub type Result<T> = std::result::Result<T, Error>;

/// Sent to the interface as `{ kind, message }`.
#[derive(Debug, Clone, PartialEq, thiserror::Error, Serialize)]
#[serde(tag = "kind", content = "message", rename_all = "snake_case")]
pub enum Error {
    /// The saved sign-in no longer works; the user has to sign in again.
    #[error("{0}")]
    SignedOut(String),
    #[error("Could not reach the mail service: {0}")]
    Network(String),
    #[error("The mail service refused the request: {0}")]
    Api(String),
    /// The connection failed after the message was handed over, so it may or
    /// may not have gone out. Never retried automatically.
    #[error("The connection dropped while sending. Check Sent before trying again, because the message may have gone out. ({0})")]
    MaybeSent(String),
    #[error("{0}")]
    Invalid(String),
}

impl Error {
    pub fn invalid(message: impl Into<String>) -> Self {
        Error::Invalid(message.into())
    }
}
