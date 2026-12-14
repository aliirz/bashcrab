//! One lazy transport for liter-llm's unary and streaming requests.
use bytes::Bytes;
use futures_util::StreamExt;
use liter_llm::{HttpTransport, TransportBody, TransportError, TransportFuture, TransportResponse};
use std::time::Duration;
use tokio::sync::OnceCell;

#[derive(Default)]
pub(super) struct SharedTransport {
    http: OnceCell<reqwest_transport::Client>,
    https: OnceCell<reqwest_transport::Client>,
}

impl SharedTransport {
    async fn client(&self, tls: bool) -> Result<&reqwest_transport::Client, TransportError> {
        let cell = if tls { &self.https } else { &self.http };
        cell.get_or_try_init(|| async {
            liter_llm::ensure_crypto_provider();
            tracing::debug!(tls, "initializing shared model transport");
            let mut builder = reqwest_transport::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .redirect(reqwest_transport::redirect::Policy::none());
            if !tls {
                // HTTP needs no trust store. Redirects are disabled, and HTTPS
                // requests always use the separate normally verified client.
                builder = builder.tls_certs_only(std::iter::empty());
            }
            builder.build().map_err(transport_error)
        })
        .await
    }
}

fn transport_error(error: reqwest_transport::Error) -> TransportError {
    TransportError::Failed {
        timed_out: error.is_timeout(),
        may_have_reached_server: error.is_timeout() && !error.is_connect(),
        message: error.without_url().to_string(),
    }
}

impl HttpTransport for SharedTransport {
    fn execute<'a>(
        &'a self,
        request: http::Request<Bytes>,
    ) -> TransportFuture<'a, Result<TransportResponse, TransportError>> {
        Box::pin(async move {
            // HTTP destinations may still use TLS to an HTTPS proxy.
            let tls = request.uri().scheme_str() == Some("https")
                || ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
                    .iter()
                    .filter_map(|key| std::env::var(key).ok())
                    .any(|value| value.to_ascii_lowercase().starts_with("https://"));
            let request = reqwest_transport::Request::try_from(request)
                .map_err(|error| TransportError::failed(error.to_string()))?;
            let response = self
                .client(tls)
                .await?
                .execute(request)
                .await
                .map_err(transport_error)?;
            let status = response.status();
            let headers = response.headers().clone();
            let mut result = http::Response::new(TransportBody::from_stream(
                response
                    .bytes_stream()
                    .map(|chunk| chunk.map_err(transport_error)),
            ));
            *result.status_mut() = status;
            *result.headers_mut() = headers;
            Ok(result)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn clients_are_lazy_and_reused_by_scheme() {
        let transport = SharedTransport::default();
        assert!(transport.http.get().is_none());
        assert!(transport.https.get().is_none());
        let first = transport.client(false).await.unwrap();
        assert!(std::ptr::eq(first, transport.client(false).await.unwrap()));
        assert!(transport.https.get().is_none());
        let secure = transport.client(true).await.unwrap();
        assert!(std::ptr::eq(secure, transport.client(true).await.unwrap()));
    }
}
