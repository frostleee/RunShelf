//! RunShelf's filesystem-independent models and local storage boundaries.
pub mod import;
pub mod model;
pub mod secrets;
pub mod settings;

pub use import::*;
pub use model::*;
pub use secrets::*;
pub use settings::*;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Validation(String),
    #[error("Файл недоступен: {0}")]
    Io(#[from] std::io::Error),
    #[error("Некорректный JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Некорректный архив: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("Защищённое хранилище недоступно: {0}")]
    Secret(String),
}
pub type Result<T> = std::result::Result<T, Error>;
