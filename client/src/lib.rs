mod generated;
mod otel;

pub use generated::*;

impl progenitor_client::ClientHooks for Client {
    async fn pre<E>(
        &self,
        request: &mut reqwest::Request,
        _info: &progenitor_client::OperationInfo,
    ) -> Result<(), Error<E>> {
        otel::inject_opentelemetry_context_into_request(request);
        Ok(())
    }
}
