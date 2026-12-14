//! Bounded HTTPS transport shared by public research tools.
use reqwest::Client;
use std::time::Duration;

const MAX_RESPONSE_BYTES: usize = 128 * 1024;

pub(crate) fn research_client() -> Option<Client> {
    Client::builder()
        .no_proxy()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()
        .ok()
}

pub(crate) async fn research_response(
    request: reqwest::RequestBuilder,
) -> Result<Vec<u8>, &'static str> {
    let mut response = request.send().await.map_err(|_| "unavailable")?;
    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err("rate_limited");
    }
    if !response.status().is_success() {
        return Err("unavailable");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "unavailable")? {
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err("invalid_response");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
