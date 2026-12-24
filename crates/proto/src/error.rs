pub type Result<T> = std::result::Result<T, ProtoError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProtoError {
    #[error("malformed packet")]
    Malformed,
    #[error("protocol version {0} is not supported")]
    Version(u8),
    /// Forged, corrupted, or sealed with another key.
    #[error("packet failed authentication")]
    Authentication,
    /// Seen before, or too old to tell.
    #[error("replayed or outdated packet")]
    Replayed,
    #[error("payload or frame is too large, or empty")]
    Size,
}
