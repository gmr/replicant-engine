//! Session-local replay of uncertain mutations without generating new keys.
use reqwest::Method;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Clone)]
pub struct Mutation {
    pub method: Method,
    pub path: String,
    pub body: Option<Value>,
    pub key: String,
}
#[derive(Default)]
pub struct RequestHistory {
    pending: BTreeMap<String, Mutation>,
}
impl RequestHistory {
    pub fn prepare(
        &mut self,
        method: Method,
        path: String,
        body: Option<Value>,
    ) -> Result<Mutation, &'static str> {
        if method != Method::GET && self.pending.len() >= 64 {
            return Err(
                "64 requests have uncertain outcomes. Use pending and retry <id> before sending more mutations.",
            );
        }
        let request = Mutation {
            method,
            path,
            body,
            key: Uuid::new_v4().to_string(),
        };
        if request.method != Method::GET {
            self.pending.insert(request.key.clone(), request.clone());
        }
        Ok(request)
    }
    pub fn retry(&self, key: &str) -> Result<Mutation, &'static str> {
        self.pending
            .get(key)
            .cloned()
            .ok_or("Unknown pending request. Use pending to list request IDs.")
    }
    pub fn resolve(&mut self, key: &str) {
        self.pending.remove(key);
    }
    pub fn summary(&self) -> Value {
        json!(
            self.pending
                .values()
                .map(|r| json!({"request_id": r.key, "method": r.method.as_str(), "path": r.path}))
                .collect::<Vec<_>>()
        )
    }
}
