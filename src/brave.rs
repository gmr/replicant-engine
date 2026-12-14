//! Fixed-endpoint public search. Result excerpts live only in the current request.
use crate::research_http::{research_client, research_response};
use reqwest::{Client, Url, header::HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};

const ENDPOINT: &str = "https://api.search.brave.com/res/v1/llm/context";

pub(crate) struct Brave {
    client: Client,
    key: HeaderValue,
    #[cfg(test)]
    test_endpoint: Option<String>,
}

impl Brave {
    pub(crate) fn new(api_key: &str) -> Option<Self> {
        let mut key = HeaderValue::from_str(api_key).ok()?;
        if key.is_empty() {
            return None;
        }
        key.set_sensitive(true);
        let client = research_client()?;
        Some(Self {
            client,
            key,
            #[cfg(test)]
            test_endpoint: None,
        })
    }

    pub(crate) async fn search(&self, query: &str) -> Result<Vec<Value>, &'static str> {
        #[cfg(test)]
        if let Some(endpoint) = &self.test_endpoint {
            return self.search_at(endpoint, query).await;
        }
        self.search_at(ENDPOINT, query).await
    }

    #[cfg(test)]
    pub(crate) fn fixture(test_endpoint: String) -> Self {
        Self {
            client: Client::builder().no_proxy().build().unwrap(),
            key: HeaderValue::from_static("fixture-key"),
            test_endpoint: Some(test_endpoint),
        }
    }

    async fn search_at(&self, endpoint: &str, query: &str) -> Result<Vec<Value>, &'static str> {
        let request = self
            .client
            .post(endpoint)
            .header("X-Subscription-Token", self.key.clone())
            .json(&json!({
                "q": query, "maximum_number_of_urls": 4, "maximum_number_of_tokens": 1024,
                "enable_local": false, "operators": false, "safesearch": "strict"
            }));
        let bytes = research_response(request).await?;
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
            test_endpoint: None,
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
