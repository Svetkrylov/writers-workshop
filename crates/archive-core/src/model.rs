use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub description: String,
    pub sample: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Character,
    Organization,
    Country,
    Place,
    Event,
    Lore,
}

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::Character,
        Self::Organization,
        Self::Country,
        Self::Place,
        Self::Event,
        Self::Lore,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Character => "character",
            Self::Organization => "organization",
            Self::Country => "country",
            Self::Place => "place",
            Self::Event => "event",
            Self::Lore => "lore",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Character => "Персонаж",
            Self::Organization => "Организация",
            Self::Country => "Страна",
            Self::Place => "Место",
            Self::Event => "Событие",
            Self::Lore => "Лор",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomRecordType {
    pub id: String,
    pub name: String,
    pub base_kind: Kind,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Subcategory {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_type_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RelativeOrder {
    Before,
    After,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Timing {
    pub year: Option<i32>,
    pub end_year: Option<i32>,
    pub approximate: bool,
    pub label: String,
    pub chapter: Option<u32>,
    pub anchor_id: Option<String>,
    pub order: Option<RelativeOrder>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_type_id: Option<String>,
    pub title: String,
    pub summary: String,
    pub aliases: Vec<String>,
    pub tags: Vec<String>,
    #[serde(default)]
    pub subcategory_id: Option<String>,
    pub properties: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<crate::analysis::RecordFact>,
    pub timing: Timing,
    pub source_id: Option<String>,
    pub source_paragraph: Option<u32>,
    pub archived: bool,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceLocation {
    pub source_id: String,
    pub paragraph: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Relation {
    pub id: String,
    pub source_id: String,
    pub target_id: String,
    pub label: String,
    pub directed: bool,
    pub start_event_id: Option<String>,
    pub end_event_id: Option<String>,
    pub end_unknown: bool,
    #[serde(default)]
    pub evidence: Option<EvidenceLocation>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceInfo {
    pub id: String,
    pub title: String,
    pub paragraph_count: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    #[serde(flatten)]
    pub info: SourceInfo,
    pub body: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct World {
    pub project: Project,
    pub records: Vec<Record>,
    pub relations: Vec<Relation>,
    pub sources: Vec<SourceInfo>,
    pub subcategories: Vec<Subcategory>,
    pub tags: Vec<String>,
    pub custom_record_types: Vec<CustomRecordType>,
}
