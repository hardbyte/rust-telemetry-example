//! Sends spans, logs and Awa's metrics to the collector, as `OTEL_EXPORTER_OTLP_ENDPOINT` and
//! `OTEL_SERVICE_NAME` say.

use anyhow::Result;
use opentelemetry::trace::TracerProvider;
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_otlp::{LogExporter, MetricExporter, SpanExporter};
use opentelemetry_sdk::{
    logs::SdkLoggerProvider, metrics::SdkMeterProvider, trace::SdkTracerProvider,
};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Layer};

pub struct Telemetry {
    traces: SdkTracerProvider,
    logs: SdkLoggerProvider,
    metrics: SdkMeterProvider,
}

pub fn init() -> Result<Telemetry> {
    let traces = SdkTracerProvider::builder()
        .with_batch_exporter(SpanExporter::builder().with_tonic().build()?)
        .build();
    let logs = SdkLoggerProvider::builder()
        .with_batch_exporter(LogExporter::builder().with_tonic().build()?)
        .build();
    let metrics = SdkMeterProvider::builder()
        .with_periodic_exporter(MetricExporter::builder().with_tonic().build()?)
        .build();
    // Awa takes its meter from here.
    opentelemetry::global::set_meter_provider(metrics.clone());

    // The exporters log through these crates, and each log would cause another export.
    let levels = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into());
    let to_collector = EnvFilter::try_new(format!(
        "{levels},hyper=off,h2=off,tonic=off,tower=off,opentelemetry=off"
    ))?;
    tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(traces.tracer("ingestion-worker")))
        .with(OpenTelemetryTracingBridge::new(&logs))
        .with(to_collector)
        .with(tracing_subscriber::fmt::layer().json().boxed())
        .init();
    Ok(Telemetry {
        traces,
        logs,
        metrics,
    })
}

impl Telemetry {
    pub fn shutdown(self) {
        let results = [
            self.traces.shutdown(),
            self.logs.shutdown(),
            self.metrics.shutdown(),
        ];
        for error in results.into_iter().filter_map(Result::err) {
            eprintln!("Can't send the last telemetry: {error}");
        }
    }
}
