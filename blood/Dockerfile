# The book app in Blood. Its context is the folder above, for the migrations.
FROM debian:trixie-slim AS build
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates clang curl git lld
ARG BLOOD=0.0.28
RUN curl -fsSL https://raw.githubusercontent.com/anomalyco/blood/v$BLOOD/tools/install/install.sh \
    | sh -s -- --version $BLOOD
WORKDIR /src
COPY blood/ .
# Not for the processor of the machine that builds it, as is usual.
RUN BLOOD_CPU=generic ~/.blood/bin/blood build bookapp.main --release -o /bookapp

FROM debian:trixie-slim
COPY --from=build /bookapp /usr/local/bin/
COPY bookapp-dal/migrations /migrations
ENV MIGRATIONS=/migrations
CMD ["bookapp"]
