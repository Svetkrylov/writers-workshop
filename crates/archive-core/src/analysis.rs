use crate::model::{Kind, RelativeOrder};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod article_synthesis;
pub mod chapters;
pub mod encyclopedia;
mod graph;
pub mod maintenance;
pub mod pipeline;
mod project_context;
mod quality;
mod scenes;
mod temporal;

/// Language of the analysis prose. Names and evidence always retain the source spelling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnalysisLanguage {
    #[default]
    Source,
    Russian,
    English,
}

impl AnalysisLanguage {
    fn label(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Russian => "русский",
            Self::English => "English",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptStage {
    Catalog,
    Chronology,
    Review,
}

impl PromptStage {
    pub const ALL: [Self; 3] = [Self::Catalog, Self::Chronology, Self::Review];

    pub fn title(self) -> &'static str {
        match self {
            Self::Catalog => "Карточки и лор",
            Self::Chronology => "Хронология и связи",
            Self::Review => "Проверка и объединение",
        }
    }

    pub fn default_prompt(self) -> &'static str {
        static PROMPTS: std::sync::LazyLock<[String; 3]> = std::sync::LazyLock::new(|| {
            [
                include_str!("analysis/catalog.txt"),
                include_str!("analysis/chronology.txt"),
                include_str!("analysis/review.txt"),
            ]
            .map(|prompt| prompt.trim_end().replace("\r\n", "\n"))
        });
        &PROMPTS[self as usize]
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(transparent)]
pub struct PromptOverrides(BTreeMap<PromptStage, String>);

impl PromptOverrides {
    pub fn system_prompt(&self, stage: PromptStage) -> &str {
        self.0
            .get(&stage)
            .map(String::as_str)
            .unwrap_or_else(|| stage.default_prompt())
    }

    pub fn set(&mut self, stage: PromptStage, text: &str) -> Result<(), &'static str> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Промпт не может быть пустым. Введите текст или восстановите исходный.");
        }
        if text.chars().count() > 16_000 {
            return Err("Допустимо до 16 000 символов на промпт.");
        }
        if text == stage.default_prompt() {
            self.0.remove(&stage);
        } else {
            self.0.insert(stage, text.to_owned());
        }
        Ok(())
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedAnalysis {
    pub records: Vec<ReviewedRecord>,
    pub relations: Vec<ReviewedRelation>,
    #[serde(default)]
    pub references: Vec<ReviewedReference>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<ReviewedFact>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<ReviewedTag>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedTag {
    pub key: String,
    pub record_key: String,
    pub name: String,
    pub evidence: Excerpt,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedFact {
    pub key: String,
    pub record_key: String,
    pub claim: Claim,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimStatus {
    Stated,
    Attributed,
    Uncertain,
    Planned,
    InGame,
}

impl ClaimStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stated => "Подтверждённое сведение",
            Self::Attributed => "Сообщение",
            Self::Uncertain => "Версия",
            Self::Planned => "План",
            Self::InGame => "Внутри игры",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<encyclopedia::Question>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period: Option<encyclopedia::Period>,
    pub field: String,
    pub value: String,
    pub status: ClaimStatus,
    pub attributed_to: Option<String>,
    pub time: Option<String>,
    pub evidence: Vec<Excerpt>,
}

impl Claim {
    pub fn description(&self) -> String {
        let mut text = format!("{} — {}", self.field, self.value);
        if self.status != ClaimStatus::Stated {
            text.push_str(&format!(" · {}", self.status.label()));
        }
        if let Some(who) = &self.attributed_to {
            text.push_str(&format!(" · по словам {who}"));
        }
        if let Some(time) = &self.time {
            text.push_str(&format!(" · {time}"));
        }
        text
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordFact {
    pub source_id: String,
    #[serde(flatten)]
    pub claim: Claim,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedRecord {
    pub key: String,
    pub kind: Kind,
    pub title: String,
    pub summary: String,
    pub subcategory: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub properties: BTreeMap<String, String>,
    #[serde(default)]
    pub time_label: String,
    pub year: Option<i32>,
    pub chapter: Option<u32>,
    pub relative: Option<RelativeEvidence>,
    pub evidence: Vec<Excerpt>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RelativeEvidence {
    pub key: String,
    pub order: RelativeOrder,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedRelation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period: Option<encyclopedia::Period>,
    pub from: String,
    pub to: String,
    pub label: String,
    pub directed: bool,
    pub start: Option<String>,
    pub end: Option<String>,
    #[serde(default)]
    pub end_unknown: bool,
    pub evidence: Excerpt,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedReference {
    pub key: String,
    pub record_id: String,
    pub kind: Kind,
    pub title: String,
    pub evidence: Excerpt,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Excerpt {
    pub paragraph: u32,
    pub quote: String,
}

#[derive(Serialize)]
pub struct AppliedAnalysis {
    pub source_id: String,
    pub paragraphs: u32,
    pub records: usize,
    pub relations: usize,
    pub facts: usize,
    pub tags: usize,
}
