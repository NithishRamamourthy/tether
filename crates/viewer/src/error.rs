pub type Result<T> = std::result::Result<T, ViewerError>;

#[derive(Debug, thiserror::Error)]
pub enum ViewerError {
    #[error(transparent)]
    Media(#[from] media::MediaError),
    #[error(transparent)]
    Net(#[from] net::Error),
    #[error(transparent)]
    Proto(#[from] proto::ProtoError),
    #[error("Windows: {0}")]
    Windows(#[from] windows::core::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("the other device reports: {0}")]
    Host(String),
}
