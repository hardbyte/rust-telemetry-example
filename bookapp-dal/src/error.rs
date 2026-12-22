use thiserror::Error;

#[derive(Debug, Error)]
pub enum DalError {
    #[error("Book not found: {id}")]
    BookNotFound { id: i32 },

    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),
}

pub type Result<T> = std::result::Result<T, DalError>;
