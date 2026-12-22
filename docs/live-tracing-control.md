# Live control of tracing

Change what the services record, how many traces they start, and what Grafana
Alloy keeps, by editing files while everything runs. Nothing is rebuilt or
restarted.

```shell
docker compose -f docker-compose.yaml -f docker-compose.alloy.yaml --profile default up --build
```

The overlay puts [Grafana Alloy](https://github.com/grafana/alloy) between the
services and the telemetry stack. Its UI is at [localhost:12345](http://localhost:12345).

| Edit this file in `telemetry-config/live/` | It changes | Applied by |
|---|---|---|
| `filters/bookapp.json`, `filters/backend.json` | Which spans and events the process records | The service, `live_filter.rs` |
| `alloy/sampling.json` | Which share of traces the process starts | The service, polling Alloy, `remote_sampler.rs` |
| `alloy/trace-policy.alloy` | Which finished traces are kept | Alloy |

Each is polled every two seconds in this setup. An invalid file is reported in the
log and the last good one stays in force.

The filter files start at `info`, which is quieter than the services' own startup
filters, so that there is detail to turn on.

## Which one to use

- **More detail** can only come from the process. Alloy never sees a span that the
  process filtered out.
- **Fewer kinds of span** also belongs in the process. When the process filters out a
  span in the middle of a trace, its children attach to the nearest recorded
  ancestor. When Alloy drops the same span, its children lose their parent.
- **Fewer traces** can be decided at the start, by head sampling, which saves the
  work in the process but cannot know which traces will fail. Or it can be decided
  at the end, by tail sampling in Alloy, which can keep every error.

## Filters

Each output takes [`EnvFilter` directives](https://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html#directives):

```json
{
  "traces": "info,bookapp_dal=debug",
  "logs": "info",
  "stdout": "warn"
}
```

`GET /books` now has a `get_all_books_from_db` span. An output left out of the
document returns to its startup filter, and so do all of them if the file is
deleted.

A directive can select a single request. This records everything beneath requests
for one path, and leaves the others alone:

```json
{ "traces": "info,[{url.path=/books/1}]=trace" }
```

Things to know:

- Fields written with `?` or `%`, and most `#[instrument]` arguments, are compared as
  text. A bare number only matches a field recorded as a number, so select those with
  an anchored regular expression: `[get_book{id=^1$}]=trace`.
- A field directive makes every disabled callsite in the process evaluate the
  filter. Remove it when you are done.
- Targets match by plain prefix: `bookapp=debug` also covers `bookapp_dal`.
- A new filter applies to new spans. A span that is already open keeps the decision
  made when it was created.
- `h2`, `hyper`, `tonic` and similar crates are capped, because the OTLP exporter uses
  them and would report on its own exports. A more specific target such as
  `h2::codec=trace` still gets past the cap.
- A `release_max_level_*` feature of the `tracing` crate removes callsites at compile
  time. No filter can bring those back.

## Sampling at the start

The services ask Alloy's `otelcol.extension.jaeger_remote_sampling` for their rate,
using the standard settings:

```shell
OTEL_TRACES_SAMPLER=parentbased_jaeger_remote
OTEL_TRACES_SAMPLER_ARG=endpoint=http://alloy:5778/sampling,pollingIntervalMs=2000,initialSamplingRate=1.0
```

`sampling.json` can also set a rate for each root span name:

```json
{
  "service": "bookapp",
  "type": "probabilistic",
  "param": 0.1,
  "operation_strategies": [
    { "operation": "GET /books/{id}", "type": "probabilistic", "param": 1.0 }
  ]
}
```

`opentelemetry_sdk` 0.32 cannot read Alloy's response by itself: it requires fields
that Alloy leaves out. `remote_sampler.rs` fills them in.

Metrics derived from spans count only the traces that are sampled.

## Sampling at the end

`trace-policy.alloy` keeps every trace with an error or lasting over 500 ms, and a
percentage of the rest. Lower `sampling_percentage` to keep fewer ordinary traces.

Tail sampling needs all the spans of a trace in one Alloy instance. With several
instances, put a layer with `otelcol.exporter.loadbalancing` in front, keyed by
trace ID.

## In Kubernetes

Restrict who can change these files. A `trace` filter can send query details and
request data to the telemetry stack.

Mount the filter documents from a ConfigMap as a directory. A `subPath` mount is
never updated. The kubelet refreshes mounted ConfigMaps periodically, so expect a
change to take up to a minute or so to arrive.
