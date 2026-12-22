//! Head sampling whose rates are served by the collector.
//!
//! Grafana Alloy (`otelcol.extension.jaeger_remote_sampling`) and the OpenTelemetry
//! Collector serve per-service sampling rates over the Jaeger remote sampling
//! protocol. The SDK polls them, so a rate changes without a restart.

use std::time::Duration;

use async_trait::async_trait;
use opentelemetry_http::{Bytes, HttpClient, HttpError, Request, Response};
use opentelemetry_sdk::runtime::Tokio;
use opentelemetry_sdk::trace::Sampler;
use serde_json::{json, Value};

const DEFAULT_ENDPOINT: &str = "http://localhost:5778/sampling";
const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(60);

/// Builds the sampler for `OTEL_TRACES_SAMPLER=parentbased_jaeger_remote`, which the
/// SDK knows but does not build itself. Any other value is left to the SDK.
///
/// `OTEL_TRACES_SAMPLER_ARG` follows the specification:
/// `endpoint=http://alloy:5778/sampling,pollingIntervalMs=5000,initialSamplingRate=1.0`
pub fn from_env(service_name: &str) -> Option<Sampler> {
    if std::env::var("OTEL_TRACES_SAMPLER").ok()? != "parentbased_jaeger_remote" {
        return None;
    }
    let arg = std::env::var("OTEL_TRACES_SAMPLER_ARG").unwrap_or_default();
    let arg = SamplerArg::parse(&arg);

    let client = LenientClient(
        reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .expect("Failed to create the sampling HTTP client"),
    );
    let remote = Sampler::jaeger_remote(
        Tokio,
        client,
        Sampler::TraceIdRatioBased(arg.initial_rate),
        service_name.to_owned(),
    )
    .with_endpoint(arg.endpoint)
    .with_update_interval(arg.poll_interval)
    .build()
    .expect("Failed to create the remote sampler");

    // Only the root span asks the remote strategy, so a trace is kept or dropped whole.
    Some(Sampler::ParentBased(Box::new(remote)))
}

#[derive(Debug, PartialEq)]
struct SamplerArg {
    endpoint: String,
    poll_interval: Duration,
    initial_rate: f64,
}

impl SamplerArg {
    fn parse(arg: &str) -> Self {
        let mut parsed = Self {
            endpoint: DEFAULT_ENDPOINT.to_owned(),
            poll_interval: DEFAULT_POLL_INTERVAL,
            initial_rate: 1.0,
        };
        for (key, value) in arg.split(',').filter_map(|pair| pair.split_once('=')) {
            match key.trim() {
                "endpoint" => parsed.endpoint = value.trim().to_owned(),
                "pollingIntervalMs" => {
                    if let Ok(millis @ 1..) = value.trim().parse() {
                        parsed.poll_interval = Duration::from_millis(millis);
                    }
                }
                "initialSamplingRate" => {
                    if let Ok(rate @ 0.0..=1.0) = value.trim().parse() {
                        parsed.initial_rate = rate;
                    }
                }
                _ => {}
            }
        }
        parsed
    }
}

/// Fills in the fields that `opentelemetry_sdk` 0.32 requires and the collector
/// leaves out.
///
/// The collector encodes the response as protobuf JSON, which omits fields holding
/// their default value and writes `strategyType` as a number. The SDK refuses both,
/// and then keeps its initial rate for ever.
#[derive(Debug)]
struct LenientClient(reqwest::Client);

#[async_trait]
impl HttpClient for LenientClient {
    async fn send_bytes(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        let response = self.0.send_bytes(request).await?;
        let (parts, body) = response.into_parts();
        let body = complete_strategy(&body)?;
        Ok(Response::from_parts(parts, body))
    }
}

fn complete_strategy(body: &[u8]) -> Result<Bytes, serde_json::Error> {
    let mut strategy: Value = serde_json::from_slice(body)?;
    let is_rate_limiting = strategy.get("rateLimitingSampling").is_some();
    if let Some(fields) = strategy.as_object_mut() {
        let strategy_type = if is_rate_limiting {
            "RATELIMITING"
        } else {
            "PROBABILISTIC"
        };
        fields.insert("strategyType".into(), strategy_type.into());
    }

    fill(&mut strategy, "/probabilisticSampling", "samplingRate");
    fill(&mut strategy, "/rateLimitingSampling", "maxTracesPerSecond");
    for field in [
        "defaultSamplingProbability",
        "defaultLowerBoundTracesPerSecond",
        "defaultUpperBoundTracesPerSecond",
    ] {
        fill(&mut strategy, "/operationSampling", field);
    }
    if let Some(operations) = strategy
        .pointer_mut("/operationSampling/perOperationStrategies")
        .and_then(Value::as_array_mut)
    {
        for operation in operations {
            fill(operation, "/probabilisticSampling", "samplingRate");
        }
    }
    serde_json::to_vec(&strategy).map(Bytes::from)
}

/// Sets `field` to zero in the object at `pointer`, if that object lacks it.
fn fill(value: &mut Value, pointer: &str, field: &str) {
    if let Some(object) = value.pointer_mut(pointer).and_then(Value::as_object_mut) {
        object.entry(field).or_insert(json!(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completed(body: &str) -> Value {
        serde_json::from_slice(&complete_strategy(body.as_bytes()).unwrap()).unwrap()
    }

    #[test]
    fn a_zero_rate_is_filled_in() {
        assert_eq!(
            completed(r#"{"probabilisticSampling":{}}"#),
            json!({"strategyType": "PROBABILISTIC", "probabilisticSampling": {"samplingRate": 0}})
        );
    }

    #[test]
    fn a_numeric_strategy_type_is_renamed() {
        assert_eq!(
            completed(r#"{"strategyType":1,"rateLimitingSampling":{"maxTracesPerSecond":5}}"#),
            json!({"strategyType": "RATELIMITING", "rateLimitingSampling": {"maxTracesPerSecond": 5}})
        );
    }

    #[test]
    fn per_operation_rates_are_filled_in() {
        assert_eq!(
            completed(
                r#"{"probabilisticSampling":{},"operationSampling":{"perOperationStrategies":[{"operation":"GET /health","probabilisticSampling":{}}]}}"#
            ),
            json!({
                "strategyType": "PROBABILISTIC",
                "probabilisticSampling": {"samplingRate": 0},
                "operationSampling": {
                    "defaultSamplingProbability": 0,
                    "defaultLowerBoundTracesPerSecond": 0,
                    "defaultUpperBoundTracesPerSecond": 0,
                    "perOperationStrategies": [
                        {"operation": "GET /health", "probabilisticSampling": {"samplingRate": 0}}
                    ]
                }
            })
        );
    }

    #[test]
    fn an_impossible_initial_rate_is_ignored() {
        for rate in ["-1", "2", "NaN"] {
            let arg = SamplerArg::parse(&format!("initialSamplingRate={rate}"));
            assert_eq!(arg.initial_rate, 1.0, "{rate}");
        }
    }

    #[test]
    fn the_sampler_argument_is_parsed() {
        assert_eq!(
            SamplerArg::parse(
                "endpoint=http://alloy:5778/sampling,pollingIntervalMs=2000,initialSamplingRate=0.25"
            ),
            SamplerArg {
                endpoint: "http://alloy:5778/sampling".into(),
                poll_interval: Duration::from_secs(2),
                initial_rate: 0.25,
            }
        );
    }
}
