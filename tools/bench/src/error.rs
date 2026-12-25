use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, BenchError>;

#[derive(Debug, thiserror::Error)]
pub enum BenchError {
    #[error(transparent)]
    Media(#[from] media::MediaError),
    #[error(transparent)]
    Viewer(#[from] viewer::ViewerError),
    #[error("Windows: {0}")]
    Windows(#[from] windows::core::Error),
    #[error("cannot write {}: {source}", path.display())]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot start a thread: {0}")]
    Spawn(std::io::Error),
    #[error("the decoder returned frame {got} for frame {sent}")]
    WrongFrame { sent: u64, got: u64 },
    #[error("{0}")]
    Run(String),
}
