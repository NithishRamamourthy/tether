pub type Result<T> = std::result::Result<T, Error>;

/// None of these reaches the user as text: the program that pastes gets an error code.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("something else was copied since")]
    Gone,
    #[error("too much to copy")]
    TooBig,
    #[error("the content could not be read")]
    Failed,
    #[error("the connection was lost")]
    Lost,
    #[error("the other device sent something unexpected")]
    Protocol,
    #[cfg(windows)]
    #[error("Windows: {0}")]
    Windows(#[from] windows::core::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl From<net::ConnectionError> for Error {
    fn from(_: net::ConnectionError) -> Self {
        Self::Lost
    }
}

impl From<net::WriteError> for Error {
    fn from(_: net::WriteError) -> Self {
        Self::Lost
    }
}

impl From<net::ReadExactError> for Error {
    fn from(_: net::ReadExactError) -> Self {
        Self::Lost
    }
}

impl From<net::ReadError> for Error {
    fn from(_: net::ReadError) -> Self {
        Self::Lost
    }
}
