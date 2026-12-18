use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JPEG error: {0}")]
    Jpeg(String),
    #[error("unsupported input {path}: {reason}")]
    Unsupported { path: PathBuf, reason: String },
    #[error("metadata error: {0}")]
    Metadata(String),
    #[error("ICC profile error: {0}")]
    Icc(String),
    #[error("typography error: {0}")]
    Typography(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
}

impl From<turbojpeg::Error> for Error {
    fn from(value: turbojpeg::Error) -> Self {
        Error::Jpeg(value.to_string())
    }
}

impl From<lcms2::Error> for Error {
    fn from(value: lcms2::Error) -> Self {
        Error::Icc(value.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
