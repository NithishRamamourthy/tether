use quinn::ConnectionError;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the PIN is wrong, or someone is interfering with the connection")]
    WrongPin,
    #[error("a PIN is six digits")]
    NotAPin,
    #[error("this is not a code from Tether")]
    NoTicket,
    #[error("the other device is not showing a PIN, or the PIN has expired or been used")]
    NotPairing,
    #[error("the devices are not paired")]
    NotPaired,
    #[error("the other device did not answer")]
    Unreachable,
    #[error("the other device has an older Tether, which cannot do this")]
    TooOld,
    #[error(
        "the panel is turned off there, nobody is signed in, or Tether runs there as administrator"
    )]
    NoPanel,
    #[error("the mouse cannot be shared with that device now, or it does not allow it")]
    NoMouse,
    #[error("a different device answered at that address")]
    WrongDevice,
    #[error("the other device sent something unexpected")]
    Protocol,
    #[error("the saved identity or device list is damaged: {0}")]
    Damaged(&'static str),
    #[cfg(windows)]
    #[error("Windows: {0}")]
    Windows(#[from] windows::core::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("discovery: {0}")]
    Discovery(#[from] mdns_sd::Error),
    #[error("cryptography: {0}")]
    Crypto(String),
    #[error("connection: {0}")]
    Connection(ConnectionError),
}

/// The TLS alert for a certificate that the `Verifier` does not accept.
const ACCESS_DENIED: u8 = 49;
/// The TLS alert for "none of these protocols".
const NO_PROTOCOL: u8 = 120;

/// Why we closed a connection, as told to the other side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Close {
    Done = 0,
    NotPaired = 1,
    NotPairing = 2,
    WrongPin = 3,
    Failed = 4,
    NoPanel = 5,
    NoMouse = 6,
}

impl Close {
    pub fn close(self, connection: &quinn::Connection) {
        connection.close((self as u32).into(), b"");
    }
}

impl From<ConnectionError> for Error {
    fn from(error: ConnectionError) -> Self {
        match &error {
            ConnectionError::ApplicationClosed(close) => match close.error_code.into_inner() {
                1 => Self::NotPaired,
                2 => Self::NotPairing,
                3 => Self::WrongPin,
                4 => Self::Protocol,
                5 => Self::NoPanel,
                6 => Self::NoMouse,
                _ => Self::Connection(error),
            },
            ConnectionError::TimedOut => Self::Unreachable,
            // Our own check of the other side's certificate refused it.
            ConnectionError::TransportError(e)
                if e.code == quinn::TransportErrorCode::crypto(ACCESS_DENIED) =>
            {
                Self::WrongDevice
            }
            // A refusal reaches us as the close of the connection.
            ConnectionError::ConnectionClosed(e)
                if e.error_code == quinn::TransportErrorCode::crypto(NO_PROTOCOL) =>
            {
                Self::TooOld
            }
            _ => Self::Connection(error),
        }
    }
}

impl From<quinn::WriteError> for Error {
    fn from(error: quinn::WriteError) -> Self {
        match error {
            quinn::WriteError::ConnectionLost(error) => error.into(),
            _ => Self::Protocol,
        }
    }
}

impl From<quinn::ReadExactError> for Error {
    fn from(error: quinn::ReadExactError) -> Self {
        match error {
            quinn::ReadExactError::ReadError(quinn::ReadError::ConnectionLost(error)) => {
                error.into()
            }
            _ => Self::Protocol,
        }
    }
}
