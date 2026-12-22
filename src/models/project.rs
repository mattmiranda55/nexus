use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

/// The language a Laravel app is written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Php,
    Rust,
    Go,
}

impl Language {
    pub fn label(self) -> &'static str {
        match self {
            Self::Php => "PHP",
            Self::Rust => "Rust",
            Self::Go => "Go",
        }
    }
}

/// A registered Laravel app.
#[model]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub language: Language,
    /// The tinker editor's contents, so they survive a restart.
    pub scratch: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
