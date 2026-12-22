pub mod error;
pub mod models;
pub mod repository;

// Re-export commonly used types
pub use error::{DalError, Result};
pub use models::*;
pub use repository::{BookRepository, BookRepositoryImpl};

/// Schema migrations, run by the application at startup and by the tests.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!();
