//! Fixed-endpoint public search. Result excerpts live only in the current request.
use reqwest::{Client, Url, header::HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

const ENDPOINT: &str = "https://api.search.brave.com/res/v1/llm/context";
const MAX_RESPONSE_BYTES: usize = 128 * 1024;

pub(crate) struct Brave {
    client: Client,
    key: HeaderValue,
}

impl Brave {
    pub(crate) fn from_env() -> Option<Self> {
        let mut key = HeaderValue::from_str(&std::env::var("BRAVE_SEARCH_API_KEY").ok()?).ok()?;
        if key.is_empty() {
            return None;
        }
        key.set_sensitive(true);
        let client = Client::builder()
            .no_proxy()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(12))
            .build()
            .ok()?;
        Some(Self { client, key })
    }

    pub(crate) async fn search(&self, query: &str) -> Result<Vec<Value>, &'static str> {
        self.search_at(ENDPOINT, query).await
    }

    async fn search_at(&self, endpoint: &str, query: &str) -> Result<Vec<Value>, &'static str> {
        let mut response = self
            .client
            .post(endpoint)
            .header("X-Subscription-Token", self.key.clone())
            .json(&json!({
                "q": query, "maximum_number_of_urls": 4, "maximum_number_of_tokens": 1024,
                "enable_local": false, "operators": false, "safesearch": "strict"
            }))
            .send()
            .await
            .map_err(|_| "unavailable")?;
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
        parse_results(&bytes)
    }
}

#[derive(Deserialize)]
struct Reply {
    grounding: Grounding,
}
#[derive(Deserialize)]
struct Grounding {
    generic: Vec<Hit>,
}
#[derive(Deserialize)]
struct Hit {
    title: String,
    url: String,
    snippets: Vec<String>,
}
fn clip(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max.min(text.len()))]
}

fn parse_results(bytes: &[u8]) -> Result<Vec<Value>, &'static str> {
    let reply: Reply = serde_json::from_slice(bytes).map_err(|_| "invalid_response")?;
    Ok(reply
        .grounding
        .generic
        .into_iter()
        .filter_map(|hit| {
            let url = Url::parse(&hit.url).ok()?;
            if hit.url.len() > 512
                || !matches!(url.scheme(), "http" | "https")
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return None;
            }
            let excerpts: Vec<_> = hit.snippets.iter().take(2).map(|s| clip(s, 512)).collect();
            Some(json!({"title": clip(&hit.title, 128), "url": url.as_str(), "excerpts": excerpts}))
        })
        .take(4)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn wire_request_contains_only_public_query_and_fixed_options() {
        use axum::{Json, Router, http::HeaderMap, routing::post};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route("/res/v1/llm/context", post(
            |headers: HeaderMap, Json(body): Json<Value>| async move {
                assert_eq!(headers["x-subscription-token"], "fixture-key");
                assert_eq!(body, json!({
                    "q":"Europa ocean","maximum_number_of_urls":4,"maximum_number_of_tokens":1024,
                    "enable_local":false,"operators":false,"safesearch":"strict"
                }));
                Json(json!({"grounding":{"generic":[
                    {"title":"Europa","url":"https://example.com/europa","snippets":["Example result"]}
                ]}}))
            }
        ));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let browser = Brave {
            client: Client::builder().no_proxy().build().unwrap(),
            key: HeaderValue::from_static("fixture-key"),
        };
        let hits = browser
            .search_at(&format!("http://{addr}/res/v1/llm/context"), "Europa ocean")
            .await
            .unwrap();
        assert_eq!(hits[0]["url"], "https://example.com/europa");
        server.abort();
    }

    #[test]
    fn results_are_bounded_labeled_and_skip_invalid_source_urls() {
        let long = "é".repeat(900);
        let bytes = serde_json::to_vec(&json!({"grounding": {"generic": [
            {"title":"unsafe","url":"file:///private","snippets":[]},
            {"title":"Public source","url":"https://example.com","snippets":[long, "summary", "extra"]}
        ]}})).unwrap();
        let results = parse_results(&bytes).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["url"], "https://example.com/");
        let excerpts = results[0]["excerpts"].as_array().unwrap();
        assert_eq!(excerpts.len(), 2);
        assert_eq!(excerpts[0].as_str().unwrap().len(), 512);
        assert!(parse_results(b"{}").is_err());
    }
}
