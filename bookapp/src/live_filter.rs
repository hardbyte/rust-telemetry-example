//! Tracing filters that can be changed while the process runs.
//!
//! Each telemetry output (traces, logs, stdout) has its own [`EnvFilter`] behind
//! a [`reload`] handle. When `LIVE_FILTER_FILE` is set, a background task polls
//! that JSON document and swaps the filters whenever its content changes:
//!
//! ```json
//! {"traces": "info,bookapp_dal=debug", "logs": "warn"}
//! ```
//!
//! An output the document leaves out goes back to its startup filter, and so does
//! every output when the file is removed. A document that does not parse changes
//! nothing.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use tracing::Subscriber;
use tracing_subscriber::filter::{EnvFilter, ParseError};
use tracing_subscriber::reload;

const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(5);

/// The file's content. Unknown keys are refused so that a misspelt output is
/// reported rather than ignored.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FilterDocument {
    traces: Option<String>,
    logs: Option<String>,
    stdout: Option<String>,
}

/// One output's filter: the directives it started with, the caps that hold
/// whatever the document asks for, and the handle that swaps it.
struct Output<S> {
    name: &'static str,
    startup: String,
    caps: &'static [&'static str],
    handle: reload::Handle<EnvFilter, S>,
}

impl<S: Subscriber> Output<S> {
    fn new(
        name: &'static str,
        startup: String,
        caps: &'static [&'static str],
    ) -> (reload::Layer<EnvFilter, S>, Self) {
        let (layer, handle) = reload::Layer::new(startup_filter(&startup, caps));
        let output = Self {
            name,
            startup,
            caps,
            handle,
        };
        (layer, output)
    }

    fn directives<'a>(&'a self, requested: &'a Option<String>) -> &'a str {
        requested.as_deref().unwrap_or(&self.startup)
    }
}

/// Skips a bad directive, as `EnvFilter::from_default_env` does, so that a mistake in
/// `RUST_LOG` does not stop the service.
fn startup_filter(directives: &str, caps: &[&str]) -> EnvFilter {
    with_caps(EnvFilter::builder().parse_lossy(directives), caps)
}

/// Refuses a document's filter if any directive is bad.
fn requested_filter(directives: &str, caps: &[&str]) -> Result<EnvFilter, ParseError> {
    Ok(with_caps(EnvFilter::builder().parse(directives)?, caps))
}

/// A cap replaces any directive for the same target, so it is added last.
fn with_caps(filter: EnvFilter, caps: &[&str]) -> EnvFilter {
    caps.iter().fold(filter, |filter, cap| {
        filter.add_directive(cap.parse().expect("built-in directives parse"))
    })
}

#[derive(Debug)]
enum ApplyError {
    Document(serde_json::Error),
    Directives(&'static str, ParseError),
    Reload(&'static str, reload::Error),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Document(error) => write!(f, "invalid document: {error}"),
            Self::Directives(output, error) => write!(f, "invalid `{output}` filter: {error}"),
            Self::Reload(output, error) => write!(f, "cannot reload `{output}`: {error}"),
        }
    }
}

/// The reload handles of every output.
///
/// `T`, `L` and `O` are the subscriber types beneath the three layers. They differ
/// because each `with` call on a registry wraps the previous subscriber.
pub struct LiveFilters<T, L, O> {
    traces: Output<T>,
    logs: Output<L>,
    stdout: Output<O>,
}

/// The filters to attach to the traces, logs and stdout layers, in that order.
pub type FilterLayers<T, L, O> = (
    reload::Layer<EnvFilter, T>,
    reload::Layer<EnvFilter, L>,
    reload::Layer<EnvFilter, O>,
);

/// The directives each output uses until a document says otherwise.
pub struct StartupFilters {
    pub traces: String,
    pub logs: String,
    pub stdout: String,
}

/// The OTLP exporters use these crates. Recording their telemetry would make every
/// export produce more to export, so no document can raise them.
/// See <https://github.com/open-telemetry/opentelemetry-rust/issues/761>.
///
/// `EnvFilter` matches targets by plain string prefix: `reqwest` would also cap the
/// `reqwest_tracing` client spans, so it is left out of the trace caps.
const TRACE_CAPS: &[&str] = &["h2=warn", "hyper=info", "tonic=info", "tower=info"];
const LOG_CAPS: &[&str] = &["h2=error", "hyper=error", "tonic=error", "reqwest=error"];

impl<T, L, O> LiveFilters<T, L, O>
where
    T: Subscriber,
    L: Subscriber,
    O: Subscriber,
{
    pub fn new(startup: StartupFilters) -> (FilterLayers<T, L, O>, Self) {
        let (traces_layer, traces) = Output::new("traces", startup.traces, TRACE_CAPS);
        let (logs_layer, logs) = Output::new("logs", startup.logs, LOG_CAPS);
        let (stdout_layer, stdout) = Output::new("stdout", startup.stdout, &[]);
        (
            (traces_layer, logs_layer, stdout_layer),
            Self {
                traces,
                logs,
                stdout,
            },
        )
    }

    /// Applies a document, or the startup filters when there is none. Every filter
    /// is parsed before the first one is swapped, so a bad document changes nothing.
    fn apply(&self, document: Option<&str>) -> Result<(), ApplyError> {
        let document: FilterDocument = match document {
            Some(text) => serde_json::from_str(text).map_err(ApplyError::Document)?,
            None => FilterDocument::default(),
        };
        let traces = parse_output(&self.traces, &document.traces)?;
        let logs = parse_output(&self.logs, &document.logs)?;
        let stdout = parse_output(&self.stdout, &document.stdout)?;

        reload_output(&self.traces, traces)?;
        reload_output(&self.logs, logs)?;
        reload_output(&self.stdout, stdout)?;

        tracing::info!(
            traces = self.traces.directives(&document.traces),
            logs = self.logs.directives(&document.logs),
            stdout = self.stdout.directives(&document.stdout),
            "Applied tracing filters"
        );
        Ok(())
    }
}

fn parse_output<S: Subscriber>(
    output: &Output<S>,
    requested: &Option<String>,
) -> Result<EnvFilter, ApplyError> {
    match requested {
        Some(directives) => requested_filter(directives, output.caps)
            .map_err(|error| ApplyError::Directives(output.name, error)),
        None => Ok(startup_filter(&output.startup, output.caps)),
    }
}

fn reload_output<S>(output: &Output<S>, filter: EnvFilter) -> Result<(), ApplyError> {
    output
        .handle
        .reload(filter)
        .map_err(|error| ApplyError::Reload(output.name, error))
}

impl<T, L, O> LiveFilters<T, L, O>
where
    T: Subscriber + 'static,
    L: Subscriber + 'static,
    O: Subscriber + 'static,
{
    /// Starts following `LIVE_FILTER_FILE`, if it is set.
    ///
    /// `LIVE_FILTER_POLL_SECONDS` sets the interval, 5 seconds by default.
    pub fn watch_from_env(self) {
        let Some(path) = std::env::var_os("LIVE_FILTER_FILE").filter(|path| !path.is_empty())
        else {
            return;
        };
        let interval = std::env::var("LIVE_FILTER_POLL_SECONDS")
            .ok()
            .and_then(|seconds| seconds.parse().ok())
            .filter(|seconds| *seconds > 0)
            .map_or(DEFAULT_POLL_INTERVAL, Duration::from_secs);
        tokio::spawn(self.watch(PathBuf::from(path), interval));
    }

    /// Polls the content instead of watching for file events: Kubernetes updates a
    /// mounted ConfigMap by swapping a symlink, and editors replace the file, and
    /// both lose a watch on the file itself.
    async fn watch(self, path: PathBuf, interval: Duration) {
        let mut ticks = tokio::time::interval(interval);
        let mut seen: Option<String> = None;
        loop {
            ticks.tick().await;
            let content = match read_document(&path).await {
                Ok(content) => content,
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "Cannot read tracing filters, keeping the current ones");
                    continue;
                }
            };
            if content == seen {
                continue;
            }
            if let Err(error) = self.apply(content.as_deref()) {
                tracing::warn!(path = %path.display(), %error, "Ignored tracing filters, keeping the current ones");
            }
            seen = content;
        }
    }
}

async fn read_document(path: &Path) -> std::io::Result<Option<String>> {
    match tokio::fs::read_to_string(path).await {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tracing::span::{Attributes, Id};
    use tracing_subscriber::layer::{Context, SubscriberExt};
    use tracing_subscriber::{Layer, Registry};

    /// Records the names of the spans that pass its filter.
    #[derive(Clone, Default)]
    struct SpanNames(Arc<Mutex<Vec<&'static str>>>);

    impl SpanNames {
        fn take(&self) -> Vec<&'static str> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    impl<S: Subscriber> Layer<S> for SpanNames {
        fn on_new_span(&self, attrs: &Attributes<'_>, _: &Id, _: Context<'_, S>) {
            self.0.lock().unwrap().push(attrs.metadata().name());
        }
    }

    /// Runs `check` under a subscriber whose traces filter starts as `info`.
    fn with_traces(check: impl FnOnce(&LiveFilters<Registry, Registry, Registry>, &SpanNames)) {
        let startup = StartupFilters {
            traces: "info".into(),
            logs: "info".into(),
            stdout: "info".into(),
        };
        let ((traces, _logs, _stdout), filters) = LiveFilters::new(startup);
        let names = SpanNames::default();
        let subscriber = Registry::default().with(names.clone().with_filter(traces));
        // The other two outputs stay detached, so keep their filters alive here.
        let _keep = (_logs, _stdout);
        tracing::subscriber::with_default(subscriber, || check(&filters, &names));
    }

    fn emit() {
        let _request = tracing::info_span!("request").entered();
        let _query = tracing::debug_span!(target: "bookapp_dal", "query").entered();
    }

    #[test]
    fn a_document_enables_spans_and_its_removal_disables_them() {
        with_traces(|filters, names| {
            emit();
            assert_eq!(names.take(), ["request"]);

            filters
                .apply(Some(r#"{"traces": "info,bookapp_dal=debug"}"#))
                .unwrap();
            emit();
            assert_eq!(names.take(), ["request", "query"]);

            filters.apply(None).unwrap();
            emit();
            assert_eq!(names.take(), ["request"]);
        });
    }

    #[test]
    fn a_bad_startup_directive_is_skipped() {
        let ((_, _, stdout), _filters) =
            LiveFilters::<Registry, Registry, Registry>::new(StartupFilters {
                traces: "info".into(),
                logs: "info".into(),
                stdout: "bookapp=loud,info".into(),
            });
        let names = SpanNames::default();
        let subscriber = Registry::default().with(names.clone().with_filter(stdout));
        tracing::subscriber::with_default(subscriber, emit);
        assert_eq!(names.take(), ["request"]);
    }

    #[test]
    fn a_bad_document_changes_nothing() {
        with_traces(|filters, names| {
            filters.apply(Some(r#"{"traces": "debug"}"#)).unwrap();
            for document in [
                "not json",
                r#"{"trace": "off"}"#,
                r#"{"traces": "off", "logs": "bookapp=loud"}"#,
            ] {
                filters.apply(Some(document)).unwrap_err();
                emit();
                assert_eq!(names.take(), ["request", "query"], "after {document}");
            }
        });
    }

    #[test]
    fn a_filter_can_select_one_request_by_field_value() {
        with_traces(|filters, names| {
            filters
                .apply(Some(r#"{"traces": "info,[get_book{id=42}]=debug"}"#))
                .unwrap();
            for id in [41, 42] {
                let _book = tracing::info_span!("get_book", id).entered();
                let _query = tracing::debug_span!("query").entered();
            }
            assert_eq!(names.take(), ["get_book", "get_book", "query"]);
        });
    }

    #[test]
    fn exporter_crates_stay_capped() {
        with_traces(|filters, names| {
            filters
                .apply(Some(r#"{"traces": "trace,h2=trace"}"#))
                .unwrap();
            let _frame = tracing::debug_span!(target: "h2::codec", "frame").entered();
            assert!(names.take().is_empty());
        });
    }
}
