# The book app in Blood

This is the book app of this repository, written in [Blood](https://blood-lang.org) 0.0.28. It has the same routes, tables and telemetry as the version in Rust, and passes the same telemetry tests. Blood is early and changes a lot, and its cryptography is unaudited, so this is an example, not something to run in production.

## Run it

From the root of the repository:

```shell
docker compose -f docker-compose.yaml -f blood/compose.yaml up --build app backend ingestion telemetry
curl localhost:8000/books
```

Then look at the traces in Grafana, at [localhost:3000](http://localhost:3000). The versions keep their own records of the migrations, so remove the database with `docker compose --profile default down -v` before you change from one to the other.

## How each signal gets to the collector

| | Rust | Blood |
|---|---|---|
| Spans and logs | `tracing`, with layers of OpenTelemetry | `std.Log`, with the layer `otel.http.LogSink` |
| Metrics | OpenTelemetry's meter | the package `metrics`, sent by `otel.http.Exporter` in [telemetry.blood](telemetry.blood) |
| Trace context in requests | made by middleware | read in [telemetry.blood](telemetry.blood), written in [details.blood](details.blood) |
| Level of detail | `RUST_LOG` | `LEVELS`, such as `info,bookapp.db=debug` |
| Work after a request | Kafka | [Awa](https://github.com/hardbyte/awa), a queue in Postgres, in [ingestion.blood](ingestion.blood) |

A span and its logs need nothing else to belong together. The names of spans, routes and metrics are those of the version in Rust.

## Change the level while it runs

The app uses the library of [Hītari](https://github.com/hardbyte/hitari) for Blood. Start it with `HITARI_URL` set to the address of Hītari's control service, and raise the level of one part for a while:

```shell
kubectl hitari set bookapp --logs bookapp.db=debug --traces bookapp.db=debug --for 10m
```

The filter is around the exporter, so this decides what is sent to the collector too. Without `HITARI_URL`, the level stays as it is.

## The work after a request

A new book gets a job in Awa, so Kafka isn't started. `app` adds the job in the transaction that adds the book, so there is never one without the other. It calls the SQL function `awa.insert_job`, which Awa has for other languages.

Awa has no worker for Blood. The service `ingestion` does the jobs, and is a small program in Rust, in [worker/](worker/src/main.rs). `app` writes its trace context into the job, and Awa goes on from there: one trace starts in Blood and ends in Rust. The version in Rust starts a new trace with a link instead. Awa does that too when it tries a job again.

If `ingestion` isn't running, the jobs wait. Awa removes a completed job soon after, so look in Tempo or Loki for older ones. See the jobs with:

```shell
docker compose exec db psql -U postgres bookapp -c 'SELECT id, kind, state, attempt FROM awa.jobs'
```

Hītari changes the levels of the services in Blood. The worker takes its levels from `RUST_LOG` when it starts.

## What is different

- `std.Log` has no kinds of spans. The app tells the kind in the attribute `otel.kind`, and the collector sets it, in `transform/traces/kind` of [otelcon-config.yaml](../telemetry-config/otelcon-config.yaml). Service graphs need it.
- There is no Sentry.
- The server answers one request at a time. So only `app` asks the other service about its books, as `DETAILS_URL` is set for it alone. In Rust, `backend` asks itself.

## Tests

```shell
cd blood
blood check && blood lint && blood test
```

With the services running, `cargo test -p integration-tests --test telemetry_test` checks the traces, logs and metrics of whichever version is there.
