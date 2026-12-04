use crate::{i18n, timeline::Period, view, GraphFilterState, TagChoice};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use writer_archive_core::{
    model::{EvidenceLocation, Kind, Record, Relation, World},
    storage::catalog_key,
};

#[derive(Default)]
enum Range {
    #[default]
    All,
    Events(Period),
    Chapters(Option<u32>, Option<u32>),
}

#[derive(Default)]
pub(crate) struct Filters {
    tags: BTreeSet<String>,
    require_all_tags: bool,
    kind: Option<Kind>,
    label: String,
    range: Range,
    include_undated: bool,
}

fn index(choice: i32) -> Option<usize> {
    choice.checked_sub(1)?.try_into().ok()
}

fn chapters<'a>(ordered: &[&'a Record]) -> BTreeMap<u32, &'a str> {
    let mut chapters = BTreeMap::new();
    for event in ordered {
        if let Some(chapter) = event.timing.chapter {
            let label = event.timing.label.split(" · ").next().unwrap_or("");
            let entry = chapters.entry(chapter).or_insert(label);
            if entry.is_empty() {
                *entry = label;
            }
        }
    }
    chapters
}

#[derive(Default)]
struct EvidencePositions<'a> {
    paragraphs: HashMap<(&'a str, u32), Option<u32>>,
    source_chapters: HashMap<&'a str, Option<u32>>,
}

fn remember_position<K: Eq + std::hash::Hash>(
    positions: &mut HashMap<K, Option<u32>>,
    key: K,
    value: u32,
) {
    positions
        .entry(key)
        .and_modify(|previous| {
            if *previous != Some(value) {
                *previous = None;
            }
        })
        .or_insert(Some(value));
}

impl<'a> EvidencePositions<'a> {
    fn new(ordered: &[&'a Record], chapter_order: bool) -> Self {
        let mut positions = Self::default();
        for (index, record) in ordered.iter().enumerate() {
            let Some(source) = record.source_id.as_deref() else {
                continue;
            };
            let position = if chapter_order {
                let Some(chapter) = record.timing.chapter else {
                    continue;
                };
                remember_position(&mut positions.source_chapters, source, chapter);
                chapter
            } else {
                index as u32
            };
            if let Some(paragraph) = record.source_paragraph {
                remember_position(&mut positions.paragraphs, (source, paragraph), position);
            }
        }
        positions
    }

    fn at(&self, source: &str, paragraph: Option<u32>) -> Option<u32> {
        paragraph
            .and_then(|paragraph| self.paragraphs.get(&(source, paragraph)).copied().flatten())
            // A whole source can locate evidence by chapter only if all its known
            // chapter assignments agree. This never infers an in-world event order.
            .or_else(|| self.source_chapters.get(source).copied().flatten())
    }

    fn locate(&self, evidence: &EvidenceLocation) -> Option<u32> {
        self.at(&evidence.source_id, Some(evidence.paragraph))
    }
}

impl Filters {
    pub fn apply(&mut self, ordered: &[&Record], controls: GraphFilterState) {
        self.range = match controls.period_mode {
            1 => {
                let mut period = Period::default();
                period.select(ordered, false, controls.start_index);
                period.select(ordered, true, controls.end_index);
                Range::Events(period)
            }
            2 => {
                let chapters = chapters(ordered);
                let get_chapter =
                    |choice| index(choice).and_then(|i| chapters.keys().nth(i)).copied();
                let end = get_chapter(controls.end_index);
                let start = get_chapter(controls.start_index)
                    .filter(|start| end.is_none_or(|end| *start <= end));
                Range::Chapters(start, end)
            }
            _ => Range::All,
        };
        self.require_all_tags = controls.require_all_tags;
        self.kind = index(controls.kind_index)
            .and_then(|i| Kind::ALL.get(i))
            .copied();
        self.label = controls.relation_label.chars().take(80).collect();
        self.include_undated = controls.include_undated;
    }

    pub fn set_tag(&mut self, name: &str, checked: bool) {
        if checked {
            self.tags.insert(name.into());
        } else {
            self.tags.remove(name);
        }
    }

    pub fn tags(&self, world: &World) -> Vec<TagChoice> {
        world
            .tags
            .iter()
            .map(|name| TagChoice {
                name: name.as_str().into(),
                assigned: self.tags.contains(name),
            })
            .collect()
    }

    pub fn controls(&self, world: &World, ordered: &[&Record]) -> (GraphFilterState, Vec<String>) {
        let choice = |idx: Option<usize>| idx.map_or(0, |i| i as i32 + 1);
        let (mode, start, end, bounds) = match &self.range {
            Range::All => (0, None, None, Vec::new()),
            Range::Events(period) => {
                let (start, end) = period.boundary_indices(ordered);
                let labels = ordered
                    .iter()
                    .map(|record| {
                        format!("{} · {}", record.title, view::date(record, world, false))
                    })
                    .collect();
                (1, start, end, labels)
            }
            Range::Chapters(start, end) => {
                let chapters = chapters(ordered);
                let chapter_index = |chapter| chapters.keys().position(|key| Some(*key) == chapter);
                let labels = chapters
                    .iter()
                    .map(|(chapter, label)| {
                        let heading = i18n::text(&format!("Глава {chapter}"));
                        if label.is_empty() || label.eq_ignore_ascii_case(&heading) {
                            heading
                        } else {
                            format!("{heading} · {label}")
                        }
                    })
                    .collect();
                (2, chapter_index(*start), chapter_index(*end), labels)
            }
        };
        let kind = self
            .kind
            .and_then(|kind| Kind::ALL.iter().position(|other| *other == kind));
        (
            GraphFilterState {
                period_mode: mode,
                start_index: choice(start),
                end_index: choice(end),
                tag_count: self.tags.len() as i32,
                require_all_tags: self.require_all_tags,
                kind_index: choice(kind),
                relation_label: self.label.as_str().into(),
                include_undated: self.include_undated,
                active: !self.tags.is_empty()
                    || kind.is_some()
                    || !self.label.trim().is_empty()
                    || start.is_some()
                    || end.is_some(),
            },
            std::iter::once(i18n::text("Без границы"))
                .chain(bounds)
                .collect(),
        )
    }

    pub fn scope<'a>(&'a self, ordered: &[&'a Record]) -> Scope<'a> {
        let (start, end, chapter_order) = match &self.range {
            Range::All => (None, None, false),
            Range::Events(range) => {
                let (start, end) = range.boundary_indices(ordered);
                (
                    start.map(|value| value as u32),
                    end.map(|value| value as u32),
                    false,
                )
            }
            Range::Chapters(start, end) => (*start, *end, true),
        };
        let active = start.is_some() || end.is_some();
        let evidence = if active {
            EvidencePositions::new(ordered, chapter_order)
        } else {
            EvidencePositions::default()
        };
        let positions = if active {
            ordered
                .iter()
                .enumerate()
                .filter_map(|(index, event)| {
                    let position = if chapter_order {
                        event.timing.chapter.or_else(|| {
                            evidence.at(event.source_id.as_deref()?, event.source_paragraph)
                        })?
                    } else {
                        index as u32
                    };
                    Some((event.id.as_str(), position))
                })
                .collect()
        } else {
            HashMap::new()
        };
        Scope {
            filters: self,
            label: catalog_key(&self.label),
            allow_all_dates: !active,
            chapter_order,
            start,
            end,
            positions,
            evidence,
        }
    }
}

pub(crate) struct Scope<'a> {
    filters: &'a Filters,
    label: String,
    allow_all_dates: bool,
    chapter_order: bool,
    start: Option<u32>,
    end: Option<u32>,
    positions: HashMap<&'a str, u32>,
    evidence: EvidencePositions<'a>,
}

impl Scope<'_> {
    fn includes(&self, position: u32) -> bool {
        self.start.is_none_or(|begin| position >= begin)
            && self.end.is_none_or(|end| position <= end)
    }

    pub fn focus_allowed(&self, record: &Record) -> bool {
        !record.archived
            && (self.allow_all_dates
                || record.kind != Kind::Event
                || self
                    .positions
                    .get(record.id.as_str())
                    .is_some_and(|&position| self.includes(position)))
    }

    pub fn matches_card(&self, record: &Record) -> bool {
        self.focus_allowed(record)
            && self.filters.kind.is_none_or(|kind| record.kind == kind)
            && (self.filters.tags.is_empty()
                || if self.filters.require_all_tags {
                    self.filters
                        .tags
                        .iter()
                        .all(|tag| record.tags.contains(tag))
                } else {
                    record
                        .tags
                        .iter()
                        .any(|tag| self.filters.tags.contains(tag))
                })
    }

    pub fn matches_link(&self, edge: &Relation, label: &str) -> bool {
        if !self.label.is_empty() && !label.contains(&self.label) {
            return false;
        }
        if self.allow_all_dates {
            return true;
        }
        let position = |id: Option<&str>| id.and_then(|id| self.positions.get(id).copied());
        let start = position(edge.start_event_id.as_deref());
        let end = position(edge.end_event_id.as_deref());
        if start
            .zip(self.end)
            .is_some_and(|(start, upper)| start > upper)
            || end.zip(self.start).is_some_and(|(end, lower)| {
                if self.chapter_order {
                    end < lower
                } else {
                    end <= lower
                }
            })
        {
            return false;
        }
        if start.is_some()
            || self.positions.contains_key(edge.source_id.as_str())
            || self.positions.contains_key(edge.target_id.as_str())
        {
            return true;
        }
        edge.evidence
            .as_ref()
            .and_then(|evidence| self.evidence.locate(evidence))
            .map_or_else(
                || end.is_some() || self.filters.include_undated,
                |point| match end {
                    // A known ending alone doesn't place the relationship in
                    // every earlier chapter when its first evidence is later.
                    Some(end) => self.end.is_none_or(|upper| point.min(end) <= upper),
                    None => self.includes(point),
                },
            )
    }

    pub fn include_pinned(&self) -> bool {
        self.allow_all_dates && self.label.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_relationships_from_evidence_without_replacing_explicit_bounds() {
        let filters = Filters {
            range: Range::Chapters(Some(1), Some(25)),
            ..Default::default()
        };
        let event = |id: &str, chapter, source: &str, paragraph| Record {
            id: id.into(),
            kind: Kind::Event,
            custom_type_id: None,
            title: id.into(),
            summary: String::new(),
            aliases: Vec::new(),
            tags: Vec::new(),
            subcategory_id: None,
            properties: Default::default(),
            facts: Vec::new(),
            timing: writer_archive_core::model::Timing {
                chapter: Some(chapter),
                ..Default::default()
            },
            source_id: Some(source.into()),
            source_paragraph: Some(paragraph),
            archived: false,
            updated_at: String::new(),
        };
        let first = event("first", 1, "first-chapter", 3);
        let last = event("last", 25, "combined", 4);
        let next = event("next", 26, "combined", 30);
        let later = event("later", 27, "later-chapter", 10);
        let ordered = [&first, &last, &next, &later];
        let mut link = Relation {
            id: "link".into(),
            source_id: "hero".into(),
            target_id: "friend".into(),
            label: "friends".into(),
            directed: false,
            start_event_id: None,
            end_event_id: None,
            end_unknown: false,
            evidence: None,
        };
        let evidence = |source: &str, paragraph| {
            Some(EvidenceLocation {
                source_id: source.into(),
                paragraph,
            })
        };
        let scope = filters.scope(&ordered);
        assert!(!scope.matches_link(&link, "friends"));
        link.evidence = evidence("first-chapter", 19);
        assert!(scope.matches_link(&link, "friends"));
        link.evidence = evidence("combined", 4);
        assert!(scope.matches_link(&link, "friends"));
        link.evidence = evidence("combined", 30);
        assert!(!scope.matches_link(&link, "friends"));
        link.evidence = evidence("combined", 25);
        assert!(!scope.matches_link(&link, "friends"));
        let include_undated = Filters {
            include_undated: true,
            ..filters
        };
        let scope = include_undated.scope(&ordered);
        assert!(scope.matches_link(&link, "friends"));
        link.evidence = evidence("later-chapter", 20);
        assert!(!scope.matches_link(&link, "friends"));
        link.start_event_id = Some(first.id.clone());
        assert!(scope.matches_link(&link, "friends"));
        link.start_event_id = Some(next.id.clone());
        link.evidence = evidence("combined", 4);
        assert!(!scope.matches_link(&link, "friends"));

        link.start_event_id = None;
        link.end_event_id = Some(later.id.clone());
        link.evidence = evidence("combined", 30);
        assert!(!scope.matches_link(&link, "friends"));
        link.evidence = evidence("combined", 4);
        assert!(scope.matches_link(&link, "friends"));
        link.end_event_id = None;
        let events = Filters {
            range: Range::Events(Period {
                start: Some(first.id.clone()),
                end: Some(last.id.clone()),
            }),
            ..Default::default()
        };
        let scope = events.scope(&ordered);
        assert!(scope.matches_link(&link, "friends"));
        link.evidence = evidence("combined", 30);
        assert!(!scope.matches_link(&link, "friends"));
        link.evidence = evidence("first-chapter", 19);
        assert!(!scope.matches_link(&link, "friends"));
    }
}
