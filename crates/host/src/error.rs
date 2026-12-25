pub type Result<T> = std::result::Result<T, HostError>;

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error(transparent)]
    Media(#[from] media::MediaError),
    #[error(transparent)]
    Net(#[from] net::Error),
    #[error(transparent)]
    Proto(#[from] proto::ProtoError),
    #[error(transparent)]
    Second(#[from] crate::second::SecondError),
    #[error("could not start a thread: {0}")]
    Spawn(#[from] std::io::Error),
}
