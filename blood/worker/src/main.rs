//! Works on the jobs that the book app in Blood adds to its queue in Awa.
//!
//! `ingestion-worker migrate` makes Awa's tables and stops. Without it, the worker runs until it
//! gets SIGTERM or SIGINT.

mod telemetry;

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use awa::{Client, JobArgs, JobResult, QueueConfig};
use bookapp_dal::{BookRepository, BookRepositoryImpl};
use serde::{Deserialize, Serialize};
use sqlx::postgres::PgPoolOptions;
use tokio::signal::unix::{signal, SignalKind};
use tracing::{info, warn};

/// The queue and the kind of job must be those of `blood/ingestion.blood`.
const QUEUE: &str = "book_ingestion";

#[derive(Debug, Serialize, Deserialize)]
struct IngestBook {
    book_id: i32,
}

impl JobArgs for IngestBook {
    fn kind() -> &'static str {
        "ingest_book"
    }
}

/// Awa continues the trace of the request that added the job, so nothing here handles the context.
async fn ingest(books: &BookRepositoryImpl, job: IngestBook) -> Result<JobResult> {
    info!(book_id = job.book_id, "Processing book ingestion message");
    match books.find_by_id(job.book_id).await? {
        Some(book) => info!(book_id = book.id, title = %book.title, "Ingested the book"),
        None => warn!(book_id = job.book_id, "The book is gone"),
    }
    Ok(JobResult::Completed)
}

#[tokio::main]
async fn main() -> Result<()> {
    let telemetry = telemetry::init()?;
    let result = run().await;
    telemetry.shutdown();
    result
}

async fn run() -> Result<()> {
    let url = std::env::var("DATABASE_URL").context("DATABASE_URL must be set")?;
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&url)
        .await?;

    if std::env::args().nth(1).as_deref() == Some("migrate") {
        awa::migrations::run(&pool).await?;
        info!("Migrated the queue");
        return Ok(());
    }

    let shared = Arc::new(pool.clone());
    let books = Arc::new(BookRepositoryImpl::new(shared.clone(), shared));
    let client = Client::builder(pool)
        .queue(
            QUEUE,
            QueueConfig {
                max_workers: 4,
                ..Default::default()
            },
        )
        .register::<IngestBook, _, _>(move |job, _ctx| {
            let books = books.clone();
            async move { Ok(ingest(&books, job).await?) }
        })
        .build()?;
    client.start().await?;
    info!(queue = QUEUE, "Waiting for jobs");

    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    tokio::select! {
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
    }
    client.shutdown(Duration::from_secs(5)).await;
    info!("Stopped the worker");
    Ok(())
}
