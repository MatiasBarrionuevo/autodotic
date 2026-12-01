#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not found")]
    NotFound,
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// The text shown for a failed call (to agents and in the UI); database
/// details are not leaked.
pub fn error_text(e: &Error) -> String {
    match e {
        Error::Forbidden(m) => format!("Not allowed: {m}"),
        Error::NotFound => "Not found".into(),
        Error::Invalid(m) => format!("Invalid: {m}"),
        Error::Db(_) | Error::Io(_) => "Internal error".into(),
    }
}
