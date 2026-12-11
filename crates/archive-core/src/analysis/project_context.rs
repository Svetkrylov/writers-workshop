use crate::{
    model::{Kind, Record, World},
    storage::catalog_key,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    ops::RangeInclusive,
};

pub(super) struct ProjectContext<'a> {
    world: &'a World,
    entries: Vec<ProjectCard<'a>>,
    by_id: HashMap<&'a str, usize>,
}

pub(super) struct ProjectCard<'a> {
    pub key: String,
    pub record: &'a Record,
    names: Vec<Vec<String>>,
}

impl<'a> ProjectContext<'a> {
    pub fn new(world: &'a World) -> Self {
        let entries: Vec<_> = world
            .records
            .iter()
            .filter(|record| !record.archived)
            .enumerate()
            .map(|(index, record)| ProjectCard {
                key: format!("project-{}", index + 1),
                record,
                names: std::iter::once(&record.title)
                    .chain(&record.aliases)
                    .map(|name| words(name))
                    .filter(|tokens| !tokens.is_empty())
                    .collect(),
            })
            .collect();
        let by_id = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.record.id.as_str(), index))
            .collect();
        Self {
            world,
            entries,
            by_id,
        }
    }

    pub fn select<'b, 'text>(
        &'b self,
        snippets: impl Iterator<Item = &'text str>,
        limit: usize,
        anchor: Option<(&str, RangeInclusive<u32>)>,
    ) -> Vec<&'b ProjectCard<'a>> {
        let queries: Vec<_> = snippets.map(words).collect();
        let mut hits: Vec<_> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let score = entry
                    .names
                    .iter()
                    .filter_map(|name| {
                        queries
                            .iter()
                            .filter_map(|query| name_score(name, query))
                            .max()
                    })
                    .max();
                let anchored = anchor.as_ref().is_some_and(|(source, paragraphs)| {
                    let record = entry.record;
                    (record.source_id.as_deref() == Some(source)
                        && record
                            .source_paragraph
                            .is_some_and(|p| paragraphs.contains(&p)))
                        || record.facts.iter().any(|fact| {
                            fact.source_id == *source
                                && fact
                                    .claim
                                    .evidence
                                    .iter()
                                    .any(|quote| paragraphs.contains(&quote.paragraph))
                        })
                });
                let score = if anchored {
                    200 + score.unwrap_or_default()
                } else {
                    score?
                };
                Some((score, entry))
            })
            .collect();
        hits.sort_by(|(left_score, left), (right_score, right)| {
            right_score
                .cmp(left_score)
                .then_with(|| left.record.id.cmp(&right.record.id))
        });
        let head_count = hits.len().min(limit);
        let mut selected: Vec<_> = hits
            .into_iter()
            .take(head_count)
            .map(|(_, entry)| entry)
            .collect();
        if selected.is_empty() || selected.len() >= limit {
            return selected;
        }

        let primary: HashSet<_> = selected
            .iter()
            .map(|entry| entry.record.id.as_str())
            .collect();
        let mut seen = primary.clone();
        for relation in &self.world.relations {
            let neighbor = if primary.contains(relation.source_id.as_str()) {
                relation.target_id.as_str()
            } else if primary.contains(relation.target_id.as_str()) {
                relation.source_id.as_str()
            } else {
                continue;
            };
            if let Some(index) = self.by_id.get(neighbor).filter(|_| seen.insert(neighbor)) {
                selected.push(&self.entries[*index]);
            }
            if selected.len() >= limit {
                break;
            }
        }
        selected
    }

    pub fn matching(&self, kind: Kind, title: &str, aliases: &[String]) -> Vec<&ProjectCard<'a>> {
        let names: Vec<_> = std::iter::once(title)
            .chain(aliases.iter().map(String::as_str))
            .map(words)
            .filter(|tokens| !tokens.is_empty())
            .collect();
        self.entries
            .iter()
            .filter(|entry| {
                entry.record.kind == kind && entry.names.iter().any(|name| names.contains(name))
            })
            .collect()
    }

    pub fn card(&self, record_id: &str) -> Option<&ProjectCard<'a>> {
        self.by_id.get(record_id).map(|&index| &self.entries[index])
    }

    pub fn payload(&self, cards: &[&ProjectCard<'_>], compact: bool) -> (Value, Value) {
        let selected: HashMap<_, _> = cards
            .iter()
            .map(|entry| (entry.record.id.as_str(), entry.key.as_str()))
            .collect();
        let name_limit = if compact { 92 } else { 120 };
        let summary_limit = if compact { 160 } else { 300 };
        let property_limit = if compact { 1 } else { 3 };
        let outlines: Vec<_> = cards.iter().map(|entry| {
            let record = entry.record;
            let properties: Vec<_> = record.facts.iter().rev()
                .map(|fact| json!({"field":clip(&fact.claim.field, 40),"value":clip(&fact.claim.value, 96),
                    "status":fact.claim.status,"attributed_to":fact.claim.attributed_to,"time":fact.claim.time}))
                .chain(record.properties.iter().map(|(field, value)| json!({"field":clip(field, 40),"value":clip(value, 96)})))
                .take(property_limit)
                .collect();
            let anchor = record.timing.anchor_id.as_deref().and_then(|id| selected.get(id)).copied();
            let time = (record.kind == Kind::Event).then(|| json!({
                "year":record.timing.year, "end_year":record.timing.end_year,
                "approximate":record.timing.approximate, "chapter":record.timing.chapter,
                "label":clip(&record.timing.label, 80), "relative_to":anchor,
                "order":anchor.and(record.timing.order),
            }));
            json!({"id":entry.key,"kind":record.kind, "title":clip(&record.title, name_limit),
                "aliases":record.aliases.iter().take(4).map(|name| clip(name, 70)).collect::<Vec<_>>(),
                "summary":clip(&record.summary, summary_limit), "properties":properties,"time":time})
        }).collect();
        let links: Vec<_> = self.world.relations.iter().filter_map(|relation| {
            let (from, to) = selected.get(relation.source_id.as_str()).zip(selected.get(relation.target_id.as_str()))?;
            let boundary = |id: Option<&str>| id.and_then(|id| selected.get(id).copied());
            Some(json!({"from":from,"to":to,"label":clip(&relation.label, 80),
                "directed":relation.directed, "start":boundary(relation.start_event_id.as_deref()),
                "end":boundary(relation.end_event_id.as_deref()),"end_unknown":relation.end_unknown}))
        }).take(if compact { 3 } else { 8 }).collect();
        (json!(outlines), json!(links))
    }
}

pub(super) fn clip(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

pub(super) fn mentions_name(text: &str, name: &str) -> bool {
    let tokens = words(name);
    !tokens.is_empty() && name_score(&tokens, &words(text)).is_some()
}

pub(super) fn mentions_name_part(text: &str, name: &str) -> bool {
    let tokens = words(text);
    let name = words(name);
    !name.is_empty()
        && (name_score(&name, &tokens).is_some()
            || name.iter().any(|part| {
                part.chars().count() >= 3
                    && name_score(std::slice::from_ref(part), &tokens).is_some()
            }))
}

fn words(text: &str) -> Vec<String> {
    catalog_key(text)
        .split(|character: char| !character.is_alphanumeric())
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}

fn name_score(name: &[String], query: &[String]) -> Option<usize> {
    let length: usize = name.iter().map(|word| word.chars().count()).sum();
    if length < 2 {
        return None;
    }
    query
        .windows(name.len())
        .filter_map(|window| {
            if name == window {
                return Some(100 + length);
            }
            let all_match = name.iter().zip(window).all(|(stored, actual)| {
                if stored == actual {
                    return true;
                }
                // Tolerate simple Russian case endings, without matching short names by prefix.
                if !stored
                    .chars()
                    .any(|character| ('а'..='я').contains(&character))
                {
                    return false;
                }
                let stored_len = stored.chars().count();
                let actual_len = actual.chars().count();
                let common = stored
                    .chars()
                    .zip(actual.chars())
                    .take_while(|(a, b)| a == b)
                    .count();
                stored_len.min(actual_len) >= 5
                    && stored_len.abs_diff(actual_len) <= 2
                    && common >= stored_len.min(actual_len).saturating_sub(1).max(5)
            });
            all_match.then_some(60 + length)
        })
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortened_names_are_found_only_as_context_candidates() {
        assert!(mentions_name_part("Куб передан Игорю.", "Чёрный куб"));
        assert!(mentions_name_part("Мира вернулась.", "Мира Вейл"));
        assert!(mentions_name_part("Вернулась Мира Вейл.", "Мира Вейл"));
        assert!(!mentions_name_part("Кубик передан.", "Чёрный куб"));
        assert!(!mentions_name_part("Другой предмет.", "Чёрный куб"));
    }
}
