//! Plain-text export of a creator conversation through the daemon's scoped API.
use crate::{conversation::creator_message, tui::sanitize};
use reqwest::{Client, StatusCode, Url};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    io::{self, Write},
    path::Path,
    time::Duration,
};
use uuid::Uuid;

#[derive(Deserialize)]
struct Life {
    id: Uuid,
    name: String,
    creator_id: String,
    sequence: i64,
}

#[derive(Deserialize)]
struct Page {
    items: Vec<Value>,
    next_cursor: String,
}

#[derive(Debug, thiserror::Error)]
pub enum TranscriptError {
    #[error("transcript requires a loopback HTTP URL")]
    InvalidUrl,
    #[error("daemon rejected {resource} ({status})")]
    Daemon {
        resource: &'static str,
        status: StatusCode,
    },
    #[error("reading transcripts by name requires an operator credential; use a life UUID")]
    NameRequiresOperator,
    #[error("no accessible replicant matches that name")]
    UnknownName,
    #[error("multiple replicants match that name; use a life UUID")]
    AmbiguousName,
    #[error("transcript page did not advance in journal order")]
    Sequence,
    #[error("could not read the transcript from the daemon")]
    Transport(#[from] reqwest::Error),
    #[error("{0}")]
    Io(#[from] io::Error),
}

struct Api<'a> {
    base: Url,
    client: Client,
    token: &'a str,
}

impl Api<'_> {
    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        resource: &'static str,
        cursor: Option<&str>,
    ) -> Result<T, TranscriptError> {
        let mut url = self
            .base
            .join(path)
            .map_err(|_| TranscriptError::InvalidUrl)?;
        if let Some(cursor) = cursor {
            url.query_pairs_mut().append_pair("cursor", cursor);
        }
        let response = self.client.get(url).bearer_auth(self.token).send().await?;
        if !response.status().is_success() {
            return Err(TranscriptError::Daemon {
                resource,
                status: response.status(),
            });
        }
        Ok(response.json().await?)
    }

    async fn life(&self, selector: &str) -> Result<Life, TranscriptError> {
        if let Ok(id) = Uuid::parse_str(selector) {
            return self
                .get(&format!("/v1/replicants/{id}"), "replicant", None)
                .await;
        }
        let lives: Vec<Life> = self
            .get("/v1/replicants", "replicant list", None)
            .await
            .map_err(|error| {
                if matches!(
                    error,
                    TranscriptError::Daemon {
                        status: StatusCode::FORBIDDEN,
                        ..
                    }
                ) {
                    TranscriptError::NameRequiresOperator
                } else {
                    error
                }
            })?;
        let name = selector.trim().to_lowercase();
        let mut matches = lives
            .into_iter()
            .filter(|life| life.name.to_lowercase() == name);
        let life = matches.next().ok_or(TranscriptError::UnknownName)?;
        if matches.next().is_some() {
            return Err(TranscriptError::AmbiguousName);
        }
        Ok(life)
    }
}

pub async fn write_transcript(
    selector: &str,
    url: &str,
    token_file: &Path,
    output: &mut impl Write,
) -> Result<(), TranscriptError> {
    let base = Url::parse(url).map_err(|_| TranscriptError::InvalidUrl)?;
    if base.scheme() != "http"
        || !matches!(base.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))
        || !base.username().is_empty()
        || base.password().is_some()
    {
        return Err(TranscriptError::InvalidUrl);
    }
    let token = std::fs::read_to_string(token_file)?;
    let api = Api {
        base,
        client: Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()?,
        token: token.trim(),
    };
    let life = api.life(selector).await?;
    let id = life.id.to_string();
    let path = format!("/v1/threads/{id}/messages");
    let mut cursor: Option<String> = None;
    let mut seen = 0;
    let replicant = sanitize(&life.name).replace(['\n', '\t'], " ");
    while seen < life.sequence {
        let page: Page = api
            .get(&path, "conversation page", cursor.as_deref())
            .await?;
        if page.items.is_empty() {
            break;
        }
        for event in &page.items {
            let sequence = event["sequence"]
                .as_i64()
                .ok_or(TranscriptError::Sequence)?;
            if sequence <= seen {
                return Err(TranscriptError::Sequence);
            }
            seen = sequence;
            if sequence > life.sequence {
                break;
            }
            if let Some(message) = creator_message(event, &id, &life.creator_id) {
                let speaker = if message.from_creator {
                    "Creator"
                } else {
                    &replicant
                };
                let time = sanitize(message.observed_at).replace(['\n', '\t'], " ");
                writeln!(output, "[{time}] {speaker}\n{}\n", sanitize(message.body))?;
            }
        }
        if seen < life.sequence && cursor.as_deref() == Some(page.next_cursor.as_str()) {
            return Err(TranscriptError::Sequence);
        }
        cursor = Some(page.next_cursor);
    }
    Ok(())
}
