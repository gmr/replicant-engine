//! Replicant foundations and the M1 scripted continuity slice.

pub mod clock;
pub mod config;
pub mod inference;
pub mod policy;
pub mod probe;
pub mod seed;

pub mod continuity;
mod conversation;
pub mod daemon;
pub mod transcript;
pub mod tui;

pub mod reading_demo;

pub mod local_worker;

pub mod embedding;
mod private_worker;

pub mod vector_index;

pub mod evaluation;

pub mod basalt;
pub mod ollama;
pub mod verbose;

mod brave;

mod openai_fetch;

mod research_http;

mod feed;
pub mod pdf_text;
mod reading_download;
