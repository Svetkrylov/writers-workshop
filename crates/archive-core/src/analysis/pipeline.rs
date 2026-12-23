use super::{
    project_context::{clip, mentions_name, ProjectCard, ProjectContext},
    quality,
    scenes::{self, Passage, ScenePart},
    AnalysisLanguage, Claim, ClaimStatus, Excerpt, PromptOverrides, PromptStage, RelativeEvidence,
    ReviewedAnalysis, ReviewedFact, ReviewedRecord, ReviewedReference, ReviewedRelation,
    ReviewedTag,
};
use crate::{
    model::{Kind, RelativeOrder, World},
    storage::{catalog_key, MAX_SOURCE_BYTES},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::RangeInclusive,
};

pub const MAX_INPUT_BYTES: usize = MAX_SOURCE_BYTES;
pub const MAX_FRAGMENT_KIB: u16 = 16;
const MAX_FRAGMENT_BYTES: usize = MAX_FRAGMENT_KIB as usize * 1024;
const FULL_FRAGMENT_CONTEXT: u32 = 40 * 1024;
const MIN_PARTIAL_MIDDLE_BYTES: usize = 640;
const MAX_RESTORED_QUOTE_BYTES: usize = 1024;
const SOURCE_KEY: &str = "source";
pub(super) const UNVERIFIED_YEAR: &str = "Год не подтверждён цитатой";
const LANGUAGE_RULE: &str = "Write descriptions, labels, and review notes in the language specified by the input field language. If language is source, write them in the language of the target paragraphs. Preserve the original spelling of proper names and copy evidence quotes verbatim in every language.";
const PLACE_RULE: &str = "A named location that the text explicitly identifies as the setting, origin, or destination of an actual event belongs in cards with kind place. Give it a fact about its stated role and a literal evidence quote, even when the passage provides no description of the place itself.";
const EVENT_KEY_RULE: &str = "Give each new event its own key, such as event-1. Refer to card keys in participants and relationship endpoints.";
const REANALYSIS_RULE: &str = "This is a second pass over an existing source. Existing project cards, claims and relationships are prior interpretations; the target paragraphs are the evidence. Return missing details and corrections with exact local evidence, including corrected attribution, certainty, outcomes and chronology. Omit unchanged claims. Put a matching project id in existing_id, and assign each output event its own key. For an existing event, put a material correction or new detail in clarification and cite the words that support it. If interpretations conflict, state the conflict in review_notes.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisPreset {
    Quick,
    #[default]
    Balanced,
    Detailed,
}

impl AnalysisPreset {
    pub const ALL: [Self; 3] = [Self::Quick, Self::Balanced, Self::Detailed];

    pub fn max_fragment_kib(self, via_api: bool) -> u16 {
        if via_api && self == Self::Quick {
            24
        } else {
            MAX_FRAGMENT_KIB
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FragmentationMode {
    #[default]
    Fixed,
    Semantic,
    SemanticDynamicProgramming,
    SemanticEntities,
    SemanticEnsemble,
    SemanticBalanced,
}

impl FragmentationMode {
    fn is_fixed(&self) -> bool {
        *self == Self::Fixed
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnalysisOptions {
    pub preset: AnalysisPreset,
    pub fragment_kib: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fragment_limit_kib: Option<u16>,
    #[serde(skip_serializing_if = "FragmentationMode::is_fixed")]
    pub fragmentation: FragmentationMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_batch: Option<usize>,
    #[serde(skip_serializing_if = "is_false")]
    pub review_mixed: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub relation_pass: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub relation_global: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parallel_slots: Option<u8>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, Default)]
pub struct AnalysisScope {
    pub paragraphs: Vec<RangeInclusive<u32>>,
    pub previous_source: Option<String>,
}

pub fn request_json(input: &Value) -> serde_json::Result<String> {
    use serde::ser::SerializeMap;

    let Some(fields) = input
        .as_object()
        .filter(|fields| fields.contains_key("candidates"))
    else {
        return serde_json::to_string(input);
    };
    // Review batches share the fragment. Put the varying suffix last so prefix caches can reuse it.
    let mut buffer = Vec::new();
    let mut serializer = serde_json::Serializer::new(&mut buffer);
    let mut map = serde::Serializer::serialize_map(&mut serializer, Some(fields.len()))?;
    for (key, value) in fields
        .iter()
        .filter(|(key, _)| key.as_str() != "candidates")
    {
        map.serialize_entry(key, value)?;
    }
    map.serialize_entry("candidates", &fields["candidates"])?;
    map.end()?;
    Ok(String::from_utf8(buffer).expect("serde_json produces valid UTF-8"))
}

fn fragment_budget(context: u32) -> usize {
    if context >= FULL_FRAGMENT_CONTEXT {
        MAX_FRAGMENT_BYTES
    } else {
        (context as usize / 5).clamp(480, MAX_FRAGMENT_BYTES)
    }
}

#[derive(Deserialize)]
struct Quote {
    source_id: String,
    paragraph: u32,
    quote: String,
}

impl Quote {
    fn checked(self, passages: &[Passage<'_>]) -> Option<Excerpt> {
        if self.source_id != SOURCE_KEY || self.quote.trim().is_empty() {
            return None;
        }
        let target = passages.iter().filter(|entry| {
            entry.paragraph == self.paragraph && entry.mode == "target"
        });
        if target.clone().any(|entry| entry.text.contains(&self.quote)) {
            return Some(Excerpt { paragraph: self.paragraph, quote: self.quote });
        }
        let mut restored = target.filter_map(|entry| restore_elliptical_quote(entry.text, &self.quote));
        let quote = restored.next()?;
        restored.next().is_none().then(|| Excerpt {
            paragraph: self.paragraph,
            quote: quote.into(),
        })
    }
}

fn restore_elliptical_quote<'a>(source: &'a str, quote: &str) -> Option<&'a str> {
    if !quote.contains("...") && !quote.contains('…') {
        return None;
    }
    let segments = quote.split('…').flat_map(|text| text.split("..."))
        .map(str::trim).filter(|text| !text.is_empty());
    let mut extent: Option<std::ops::Range<usize>> = None;
    for segment in segments {
        // A short common substring is too weak an anchor for restoring missing text.
        if segment.chars().filter(|character| character.is_alphanumeric()).take(12).count() < 12 {
            return None;
        }
        let mut matches = source.match_indices(segment);
        let (start, _) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        let end = start + segment.len();
        match &mut extent {
            Some(extent) if start >= extent.end => extent.end = end,
            Some(_) => return None,
            None => extent = Some(start..end),
        }
    }
    let extent = extent?;
    (extent.len() <= MAX_RESTORED_QUOTE_BYTES).then(|| &source[extent])
}

#[derive(Deserialize)]
struct Fact {
    field: String,
    value: String,
    status: ClaimStatus,
    attributed_to: Option<String>,
    time: Option<String>,
    evidence: Vec<Quote>,
}

#[derive(Deserialize)]
struct Card {
    #[serde(default)]
    key: Option<String>,
    existing_id: Option<String>,
    kind: Kind,
    title: String,
    aliases: Vec<String>,
    facts: Vec<Fact>,
    #[serde(default)]
    descriptive: bool,
    #[serde(default)]
    tags: Vec<Tag>,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
    evidence: Vec<Quote>,
}

#[derive(Deserialize)]
struct Event {
    key: String,
    existing_id: Option<String>,
    clarification: Option<String>,
    title: String,
    summary: String,
    #[serde(default)]
    participants: Vec<String>,
    status: Option<ClaimStatus>,
    attributed_to: Option<String>,
    time: Option<EventTime>,
    evidence: Vec<Quote>,
    #[serde(default)]
    tags: Vec<Tag>,
}

#[derive(Default, Deserialize)]
struct EventTime {
    calendar_year: Option<i32>,
    chapter: Option<u32>,
    label: Option<String>,
    relative_to: Option<String>,
    order: Option<RelativeOrder>,
}

#[derive(Deserialize)]
struct Edge {
    from: String,
    to: String,
    label: String,
    directed: bool,
    start: Option<String>,
    end: Option<String>,
    end_status: String,
    observed_at: Option<String>,
    evidence: Vec<Quote>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RelationRevision {
    label: String,
    directed: bool,
    reverse: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FactRevision {
    subject_key: Option<String>,
    value: String,
    status: ClaimStatus,
    attributed_to: Option<String>,
    time: Option<String>,
}

enum Revision {
    Relation(usize, ReviewedRelation),
    Fact {
        index: usize,
        claim: Claim,
        new_subject: Option<(String, Excerpt)>,
    },
}

impl Revision {
    fn changes_subject(&self) -> bool {
        matches!(
            self,
            Self::Fact {
                new_subject: Some(_),
                ..
            }
        )
    }

    fn apply(
        self,
        draft: &mut AnalysisDraft,
        project_cards: &[&ProjectCard<'_>],
        facts_by_owner: &mut HashMap<String, Vec<usize>>,
    ) -> Result<(), &'static str> {
        match self {
            Self::Relation(index, relation) => draft.packet.relations[index] = relation,
            Self::Fact {
                index,
                claim,
                new_subject,
            } => {
                if let Some((new_key, proof)) = new_subject {
                    if draft.rejected.contains(&new_key) {
                        return Err("Карточка нового владельца отклонена при перепроверке.");
                    }
                    if facts_by_owner.get(&new_key).is_some_and(|indices| {
                        indices.iter().any(|&i| {
                            let fact = &draft.packet.facts[i];
                            !draft.rejected.contains(&fact.key)
                                && same_claim(&fact.claim, &claim)
                                && fact.claim.evidence.iter().any(|existing| {
                                    claim
                                        .evidence
                                        .iter()
                                        .any(|quote| existing.paragraph == quote.paragraph)
                                })
                        })
                    }) {
                        return Err("У правильного владельца уже есть это сведение в черновике.");
                    }
                    if let Some(card) = project_cards.iter().find(|card| card.key == new_key) {
                        register_reference(draft, card, &proof);
                    }
                    let fact = &mut draft.packet.facts[index];
                    if let Some(previous) = facts_by_owner.get_mut(&fact.record_key) {
                        previous.retain(|&i| i != index);
                    }
                    facts_by_owner
                        .entry(new_key.clone())
                        .or_default()
                        .push(index);
                    fact.record_key = new_key;
                }
                draft.packet.facts[index].claim = claim;
            }
        }
        Ok(())
    }

    fn proposed(
        candidate: &Value,
        decision: &Value,
        passages: &[Passage<'_>],
        draft: &AnalysisDraft,
        review_subjects: &BTreeMap<String, ReviewSubject>,
    ) -> Option<(Self, Value)> {
        let key = candidate["key"].as_str()?;
        let mut revised = candidate.clone();
        if candidate["kind"] == "relation" {
            let proof = quotes(decision, passages).next()?;
            revised["evidence"] = json!(review_evidence(std::slice::from_ref(&proof), passages));
            let revision: RelationRevision =
                serde_json::from_value(decision["relation_revision"].clone()).ok()?;
            let index = proposal_index(key, "link-")?;
            let mut edge = draft.packet.relations.get(index)?.clone();
            if !fits(&revision.label, 80)
                || (!revision.reverse
                    && revision.directed == edge.directed
                    && catalog_key(&revision.label) == catalog_key(&edge.label))
            {
                return None;
            }
            if revision.reverse {
                std::mem::swap(&mut edge.from, &mut edge.to);
                revised["from"] = candidate["to"].clone();
                revised["to"] = candidate["from"].clone();
            }
            edge.label = revision.label.trim().into();
            edge.directed = revision.directed;
            edge.evidence = proof;
            revised["label"] = json!(edge.label);
            revised["directed"] = json!(edge.directed);
            return Some((Self::Relation(index, edge), revised));
        }
        if candidate["kind"] != "fact" {
            return None;
        }
        let index = proposal_index(key, "fact-")?;
        let previous = draft.packet.facts.get(index)?;
        let mut evidence: Vec<_> = quotes(decision, passages).take(2).collect();
        if evidence.is_empty() {
            return None;
        }
        let revision: FactRevision = if decision["fact_revision"].is_null() {
            text_subject_revision(
                previous,
                decision["correction"].as_str()?,
                &evidence,
                review_subjects,
            )?
        } else {
            serde_json::from_value(decision["fact_revision"].clone()).ok()?
        };
        if !fits(&revision.value, 1200)
            || revision
                .attributed_to
                .as_ref()
                .is_some_and(|speaker| !fits(speaker, 120))
            || revision.time.as_ref().is_some_and(|time| !fits(time, 160))
            || (revision.status == ClaimStatus::Attributed && revision.attributed_to.is_none())
        {
            return None;
        }
        let mut new_subject = None;
        if let Some(subject_key) = revision
            .subject_key
            .filter(|key| *key != previous.record_key)
        {
            let subject = review_subjects.get(subject_key.as_str())?;
            let proof = evidence
                .iter()
                .find(|quote| subject.mentioned_in(&quote.quote))?
                .clone();
            if !digit_runs(&revision.value).all(|number| {
                evidence
                    .iter()
                    .any(|quote| digit_runs(&quote.quote).any(|literal| literal == number))
            }) {
                return None;
            }
            revised["subject_key"] = json!(subject_key);
            revised["subject"] = json!(subject.title);
            revised.as_object_mut()?.remove("earlier_values");
            new_subject = Some((subject_key, proof));
        } else if decision["wrong_subject"] == true {
            return None;
        } else {
            evidence.truncate(1);
        }
        let claim = Claim {
            questions: vec![],
            period: None,
            field: previous.claim.field.clone(),
            value: revision.value.trim().into(),
            status: revision.status,
            attributed_to: revision.attributed_to,
            time: revision.time,
            evidence,
        };
        if previous.claim == claim && new_subject.is_none() {
            return None;
        }
        revised["evidence"] = json!(review_evidence(&claim.evidence, passages));
        revised["value"] = json!(claim.value);
        revised["status"] = json!(claim.status);
        revised["attributed_to"] = json!(claim.attributed_to);
        revised["time"] = json!(claim.time);
        Some((
            Self::Fact {
                index,
                claim,
                new_subject,
            },
            revised,
        ))
    }
}

#[derive(Serialize)]
struct ReviewSubject {
    title: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<String>,
}

impl ReviewSubject {
    fn mentioned_in(&self, text: &str) -> bool {
        std::iter::once(self.title.as_str())
            .chain(self.aliases.iter().map(String::as_str))
            .any(|name| mentions_name(text, name))
    }
}

fn digit_runs(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(|c: char| !c.is_ascii_digit())
        .filter(|digits| !digits.is_empty())
}

fn text_subject_revision(
    original: &ReviewedFact,
    correction: &str,
    evidence: &[Excerpt],
    subjects: &BTreeMap<String, ReviewSubject>,
) -> Option<FactRevision> {
    let claim = &original.claim;
    if !fits(correction, 320)
        || !contains_name(correction, &claim.value)
        || !evidence
            .iter()
            .any(|quote| contains_name(&quote.quote, &claim.value))
    {
        return None;
    }
    let mut matching = subjects.iter().filter(|(_, subject)| {
        subject.mentioned_in(correction)
            && evidence
                .iter()
                .any(|quote| subject.mentioned_in(&quote.quote))
    });
    let (key, _) = matching.next().filter(|_| matching.next().is_none())?;
    if key == &original.record_key {
        return None;
    }
    Some(FactRevision {
        subject_key: Some(key.clone()),
        value: claim.value.clone(),
        status: claim.status,
        attributed_to: claim.attributed_to.clone(),
        time: claim.time.clone(),
    })
}

fn wrong_subject(candidate: &Value, decision: Option<&Value>) -> bool {
    candidate["kind"] == "fact"
        && decision.is_some_and(|entry| {
            entry["wrong_subject"] == true
                || entry["fact_revision"]["subject_key"]
                    .as_str()
                    .is_some_and(|key| candidate["subject_key"].as_str() != Some(key))
        })
}

fn proposal_index(key: &str, prefix: &str) -> Option<usize> {
    key.strip_prefix(prefix)?
        .parse::<usize>()
        .ok()?
        .checked_sub(1)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AnalysisDraft {
    pub packet: ReviewedAnalysis,
    pub notes: Vec<String>,
    pub review: HashMap<String, String>,
    pub identity_choices: BTreeMap<String, Vec<ReviewedReference>>,
    pub rejected: HashSet<String>,
    used_titles: HashSet<(String, String)>,
    reference_positions: HashMap<String, usize>,
}

impl Default for AnalysisDraft {
    fn default() -> Self {
        Self::new()
    }
}

impl AnalysisDraft {
    pub(super) fn new() -> Self {
        Self {
            packet: ReviewedAnalysis {
                records: Vec::new(),
                relations: Vec::new(),
                references: Vec::new(),
                facts: Vec::new(),
                tags: Vec::new(),
            },
            notes: Vec::new(),
            review: HashMap::new(),
            identity_choices: BTreeMap::new(),
            rejected: HashSet::new(),
            used_titles: HashSet::new(),
            reference_positions: HashMap::new(),
        }
    }

    pub(super) fn index_references(&mut self) {
        self.reference_positions = self
            .packet
            .references
            .iter()
            .enumerate()
            .map(|(i, r)| (r.key.clone(), i))
            .collect();
    }

    pub fn relation_key(index: usize) -> String {
        format!("link-{}", index + 1)
    }

    pub fn choice_key(record_key: &str, index: usize) -> String {
        format!("choice-{record_key}-{}", index + 1)
    }

    fn reference(&self, key: &str) -> Option<&ReviewedReference> {
        self.reference_positions
            .get(key)
            .map(|&index| &self.packet.references[index])
    }

    /// Resolve cards added since analysis started, without changing their draft keys.
    pub fn match_project(&mut self, world: &World) {
        let context = ProjectContext::new(world);
        self.refresh_titles(world);
        let choices: Vec<_> = self
            .packet
            .records
            .iter()
            .filter_map(|entry| {
                let mut matches = context.matching(entry.kind, &entry.title, &entry.aliases);
                if let Some(previous) = self.identity_choices.get(&entry.key) {
                    for option in previous {
                        if let Some(card) = context.card(&option.record_id) {
                            matches.push(card);
                        }
                    }
                }
                (!matches.is_empty()).then_some((
                    entry.key.clone(),
                    entry.evidence[0].clone(),
                    matches,
                ))
            })
            .collect();
        self.identity_choices.clear();
        for (key, proof, matches) in choices {
            self.offer_choices(&key, &proof, &matches);
        }
    }

    pub fn refresh_titles(&mut self, world: &World) {
        self.used_titles = world
            .records
            .iter()
            .map(|record| (record.kind.as_str().into(), catalog_key(&record.title)))
            .collect();
    }

    pub fn ready_keys(
        &self,
        mut keys: HashSet<String>,
        resolved: &[ReviewedReference],
    ) -> HashSet<String> {
        let mut available: HashSet<_> = resolved
            .iter()
            .map(|reference| reference.key.as_str())
            .chain(
                self.packet
                    .references
                    .iter()
                    .filter(|reference| keys.contains(&reference.key))
                    .map(|reference| reference.key.as_str()),
            )
            .chain(
                self.identity_choices
                    .iter()
                    .filter(|(key, options)| {
                        (0..options.len()).any(|index| keys.contains(&Self::choice_key(key, index)))
                    })
                    .map(|(key, _)| key.as_str()),
            )
            .collect();
        loop {
            let count = available.len();
            for record in &self.packet.records {
                if keys.contains(&record.key)
                    && record
                        .relative
                        .as_ref()
                        .is_none_or(|anchor| available.contains(anchor.key.as_str()))
                {
                    available.insert(record.key.as_str());
                }
            }
            if count == available.len() {
                break;
            }
        }
        for record in &self.packet.records {
            if !available.contains(record.key.as_str()) {
                keys.remove(&record.key);
            }
        }
        for (key, subject) in self
            .packet
            .facts
            .iter()
            .map(|item| (&item.key, &item.record_key))
            .chain(
                self.packet
                    .tags
                    .iter()
                    .map(|item| (&item.key, &item.record_key)),
            )
        {
            if !available.contains(subject.as_str()) {
                keys.remove(key);
            }
        }
        for (index, edge) in self.packet.relations.iter().enumerate() {
            if [&edge.from, &edge.to]
                .into_iter()
                .chain(edge.start.iter())
                .chain(edge.end.iter())
                .any(|key| !available.contains(key.as_str()))
            {
                keys.remove(&Self::relation_key(index));
            }
        }
        keys
    }

    fn offer_choices(&mut self, key: &str, evidence: &Excerpt, matches: &[&ProjectCard<'_>]) {
        if matches.is_empty() {
            return;
        }
        let options = self.identity_choices.entry(key.into()).or_default();
        for card in matches {
            if !options
                .iter()
                .any(|option| option.record_id == card.record.id)
            {
                options.push(project_reference(card, key, evidence));
            }
        }
    }

    pub fn selected(&self, keys: &HashSet<String>) -> Result<ReviewedAnalysis, String> {
        self.selected_with_resolved(keys, &[])
    }

    pub fn selected_with_resolved(
        &self,
        keys: &HashSet<String>,
        resolved: &[ReviewedReference],
    ) -> Result<ReviewedAnalysis, String> {
        if keys.iter().any(|key| self.rejected.contains(key)) {
            return Err("Одно из отмеченных предложений отклонено при перепроверке.".into());
        }
        let facts: Vec<_> = self
            .packet
            .facts
            .iter()
            .filter(|fact| keys.contains(&fact.key))
            .cloned()
            .collect();
        let tags: Vec<_> = self
            .packet
            .tags
            .iter()
            .filter(|tag| keys.contains(&tag.key))
            .cloned()
            .collect();
        let mut references: Vec<_> = self
            .packet
            .references
            .iter()
            .filter(|entry| {
                keys.contains(&entry.key)
                    || facts.iter().any(|fact| fact.record_key == entry.key)
                    || tags.iter().any(|tag| tag.record_key == entry.key)
            })
            .cloned()
            .collect();
        for (key, options) in &self.identity_choices {
            let mut chosen = options
                .iter()
                .enumerate()
                .filter(|(index, _)| keys.contains(&Self::choice_key(key, *index)));
            if let Some((_, reference)) = chosen.next() {
                if keys.contains(key) || chosen.next().is_some() {
                    return Err("Для неоднозначного имени выберите одну карточку проекта.".into());
                }
                references.push(reference.clone());
            }
        }
        let needed: HashSet<_> = facts
            .iter()
            .map(|fact| fact.record_key.as_str())
            .chain(tags.iter().map(|tag| tag.record_key.as_str()))
            .chain(
                self.packet
                    .records
                    .iter()
                    .filter(|record| keys.contains(&record.key))
                    .filter_map(|record| {
                        record
                            .relative
                            .as_ref()
                            .map(|relative| relative.key.as_str())
                    }),
            )
            .chain(
                self.packet
                    .relations
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| keys.contains(&Self::relation_key(*index)))
                    .flat_map(|(_, edge)| {
                        [
                            Some(&edge.from),
                            Some(&edge.to),
                            edge.start.as_ref(),
                            edge.end.as_ref(),
                        ]
                        .into_iter()
                        .flatten()
                        .map(String::as_str)
                    }),
            )
            .collect();
        let mut selected_references: HashSet<_> =
            references.iter().map(|entry| entry.key.clone()).collect();
        references.extend(
            resolved
                .iter()
                .filter(|entry| {
                    needed.contains(entry.key.as_str())
                        && selected_references.insert(entry.key.clone())
                })
                .cloned(),
        );
        let mut available: HashSet<_> = references.iter().map(|entry| entry.key.as_str()).collect();
        let mut pending: Vec<_> = self
            .packet
            .records
            .iter()
            .filter(|entry| keys.contains(&entry.key))
            .collect();
        let mut records = Vec::new();
        let mut titles = self.used_titles.clone();
        while !pending.is_empty() {
            let ready = pending.iter().position(|entry| {
                entry
                    .relative
                    .as_ref()
                    .is_none_or(|relative| available.contains(relative.key.as_str()))
            });
            let Some(index) = ready else {
                return Err(
                    "Отметьте опорные события для выбранных карточек и проверьте порядок дат."
                        .into(),
                );
            };
            let entry = pending.remove(index);
            available.insert(entry.key.as_str());
            let mut entry = entry.clone();
            let kind = entry.kind.as_str().to_owned();
            if !titles.insert((kind.clone(), catalog_key(&entry.title))) {
                let base = clip(&entry.title, 91);
                let paragraph = entry.evidence[0].paragraph;
                let name = format!("{base} · §{paragraph}");
                entry.title = name.clone();
                let mut index = 2;
                while !titles.insert((kind.clone(), catalog_key(&entry.title))) {
                    entry.title = format!("{name} ({index})");
                    index += 1;
                }
            }
            records.push(entry);
        }
        if facts
            .iter()
            .map(|fact| &fact.record_key)
            .chain(tags.iter().map(|tag| &tag.record_key))
            .any(|key| !available.contains(key.as_str()))
        {
            return Err(
                "Для выбранного сведения отметьте новую карточку или уточните совпадение.".into(),
            );
        }
        let mut relations = Vec::new();
        for (index, edge) in self.packet.relations.iter().enumerate() {
            if !keys.contains(&Self::relation_key(index)) {
                continue;
            }
            if [&edge.from, &edge.to]
                .into_iter()
                .chain(edge.start.iter())
                .chain(edge.end.iter())
                .any(|key| !available.contains(key.as_str()))
            {
                return Err(format!(
                    "Для связи «{}» отметьте обе карточки и указанные границы времени.",
                    edge.label
                ));
            }
            relations.push(edge.clone());
        }
        Ok(ReviewedAnalysis {
            records,
            relations,
            references,
            facts,
            tags,
        })
    }
}

pub fn analyze(
    body: &str,
    prompts: &PromptOverrides,
    context: u32,
    world: Option<&World>,
    infer: impl FnMut(PromptStage, &str, &Value, &Value, usize, usize) -> Result<Value, String>,
) -> Result<AnalysisDraft, String> {
    analyze_in_language(
        body,
        prompts,
        context,
        world,
        AnalysisLanguage::Source,
        infer,
    )
}

pub fn analyze_in_language(
    body: &str,
    prompts: &PromptOverrides,
    context: u32,
    world: Option<&World>,
    language: AnalysisLanguage,
    infer: impl FnMut(PromptStage, &str, &Value, &Value, usize, usize) -> Result<Value, String>,
) -> Result<AnalysisDraft, String> {
    analyze_with_options(
        body,
        prompts,
        Some(context),
        world,
        language,
        AnalysisOptions::default(),
        infer,
    )
}

pub fn analyze_with_options(
    body: &str,
    prompts: &PromptOverrides,
    local_context: Option<u32>,
    world: Option<&World>,
    language: AnalysisLanguage,
    options: AnalysisOptions,
    infer: impl FnMut(PromptStage, &str, &Value, &Value, usize, usize) -> Result<Value, String>,
) -> Result<AnalysisDraft, String> {
    analyze_scoped(
        body,
        prompts,
        local_context,
        world,
        language,
        options,
        &AnalysisScope::default(),
        infer,
    )
}

pub fn analyze_scoped(
    body: &str,
    prompts: &PromptOverrides,
    local_context: Option<u32>,
    world: Option<&World>,
    language: AnalysisLanguage,
    options: AnalysisOptions,
    scope: &AnalysisScope,
    mut infer: impl FnMut(PromptStage, &str, &Value, &Value, usize, usize) -> Result<Value, String>,
) -> Result<AnalysisDraft, String> {
    let mut single = |request: InferenceRequest<'_>| {
        infer(
            request.stage,
            request.prompt,
            request.input,
            request.schema,
            request.index,
            request.total,
        )
    };
    analyze_scoped_with_inference(
        body,
        prompts,
        local_context,
        world,
        language,
        options,
        scope,
        &mut single,
    )
}

#[derive(Clone, Copy)]
pub struct InferenceRequest<'a> {
    pub stage: PromptStage,
    pub prompt: &'a str,
    pub input: &'a Value,
    pub schema: &'a Value,
    pub index: usize,
    pub total: usize,
}

pub trait AnalysisInference {
    fn complete(&mut self, request: InferenceRequest<'_>) -> Result<Value, String>;

    fn parallel_requests(&self) -> bool {
        false
    }

    fn complete_pair(&mut self, requests: [InferenceRequest<'_>; 2]) -> [Result<Value, String>; 2] {
        requests.map(|request| self.complete(request))
    }

    fn parallel_slots(&self) -> usize {
        if self.parallel_requests() {
            2
        } else {
            1
        }
    }

    fn complete_group(
        &mut self,
        requests: Vec<InferenceRequest<'_>>,
    ) -> Vec<Result<Value, String>> {
        if requests.len() == 2 && self.parallel_requests() {
            let requests: [InferenceRequest<'_>; 2] = match requests.try_into() {
                Ok(requests) => requests,
                Err(_) => unreachable!("two requests were checked"),
            };
            return self.complete_pair(requests).into_iter().collect();
        }
        requests
            .into_iter()
            .map(|request| self.complete(request))
            .collect()
    }
}

impl<F> AnalysisInference for F
where
    F: FnMut(InferenceRequest<'_>) -> Result<Value, String>,
{
    fn complete(&mut self, request: InferenceRequest<'_>) -> Result<Value, String> {
        self(request)
    }
}

struct StageTemplates(BTreeMap<PromptStage, (String, Value)>);

impl StageTemplates {
    fn new(
        prompts: &PromptOverrides,
        revisiting: bool,
        balanced_parts: bool,
        preset: AnalysisPreset,
    ) -> Self {
        let quick = balanced_parts && preset == AnalysisPreset::Quick;
        Self(PromptStage::ALL.into_iter().map(|stage| {
            let mut instruction = format!("{}\n\n{LANGUAGE_RULE}", prompts.system_prompt(stage));
            let checks: &[&str] = match stage {
                    PromptStage::Catalog => &[
                        PLACE_RULE, quality::IDENTITY, quality::TAGS, quality::REPORTS, quality::SYSTEM_RECORDS,
                    ],
                    PromptStage::Chronology => &[
                        EVENT_KEY_RULE, quality::RELATIONS, quality::TAGS, quality::REPORTS, quality::SYSTEM_RECORDS,
                    ],
                PromptStage::Review => &[quality::REVIEW],
            };
            for rule in checks {
                instruction.push('\n');
                instruction.push_str(rule);
            }
            if balanced_parts && stage != PromptStage::Review {
                if quick {
                    instruction.push_str("\nScan each coverage_ranges interval in order through its final target paragraph. If no intervals are supplied, scan the whole target. Keep the concrete part of each significant development in the extracted text: the stated time, amount or limit of a report or instruction, what was first noticed at a new place before later discoveries, and the explicit risk, defect or condition reported alongside an action or identification. Preserve units even if expressed in words or inherited from the same statement. Retain speaker and uncertainty. Use short entries and a decisive contiguous quotation from the paragraph that states the detail.");
                    instruction.push_str("\nCheck the [paragraph, quote] cues in interior_quotes, dialogue_quotes and boundary_quote against their full source paragraphs. Record concrete warnings, reports of actions, discoveries, failures and limitations in the fact value or event summary and cite the relevant text. Keep the specific action, goal or risk stated in dialogue. Preserve an observation at the cut even if it is only a clue to a later discovery. Include both sides of qualified results, e.g. ‘The witness recognized the voice, but most words were inaudible.’ A source citation alone does not record the detail.");
                    instruction.push_str("\nUse compact JSON. Omit optional null fields and empty optional lists. Include event time only when the text gives temporal information. Prefer one short contiguous evidence quote per statement.");
                    instruction.push('\n');
                    instruction.push_str(match stage {
                        PromptStage::Catalog => "Keep explicit, identifiable subjects' orders, warnings, quantitative conditions and discoveries as concrete facts if they materially change what is known. Omit filler and duplicate facts.",
                        PromptStage::Chronology => "Preserve distinct milestones as events even when they lead to a larger event or also imply a relationship. Keep warnings and instructions with their reasons and limits in the title or summary. Use one concise sentence per summary. Use participants for mere participation and omit redundant links.",
                        PromptStage::Review => unreachable!(),
                    });
                } else {
                    instruction.push_str("\nWhen coverage_ranges is present, read its target paragraph ranges in order. Check each range separately for significant new information and retain evidence from the middle range as well as either end. Leave a range without an entry if it has no new information. Keep the existing output schema and never cite context as evidence.");
                    if stage == PromptStage::Chronology {
                        instruction.push_str("\nIf focus=coverage_gaps, recover significant events or changes from the target ranges that existing_events missed, including a material cause, condition, or result left out of an otherwise covered event. Do not restate an existing event. Read any context only to resolve references. Return at most two new events per target range, each with a short, contiguous literal quote from that range. Return empty relations. Keep uncertainty and attribution.");
                    }
                }
            }
            if revisiting {
                instruction.push('\n');
                instruction.push_str(match stage {
                    PromptStage::Review => "Check proposed refinements against the exact target paragraphs. Saved claims are prior readings; verify any agreement or conflict against the source.",
                    _ => REANALYSIS_RULE,
                });
            }
            (stage, (instruction, schema(stage, quick)))
        }).collect())
    }

    fn request<'a>(
        &'a self,
        stage: PromptStage,
        input: &'a Value,
        (index, total): (usize, usize),
    ) -> InferenceRequest<'a> {
        let (prompt, schema) = &self.0[&stage];
        InferenceRequest {
            stage,
            prompt,
            input,
            schema,
            index,
            total,
        }
    }
}

pub fn analyze_scoped_with_inference(
    body: &str,
    prompts: &PromptOverrides,
    local_context: Option<u32>,
    world: Option<&World>,
    language: AnalysisLanguage,
    options: AnalysisOptions,
    scope: &AnalysisScope,
    infer: &mut impl AnalysisInference,
) -> Result<AnalysisDraft, String> {
    if body.trim().is_empty() || body.len() > MAX_INPUT_BYTES {
        return Err("Введите текст объёмом от одного абзаца до 32 МиБ.".into());
    }
    let budget = options.fragment_kib.map_or_else(
        || fragment_budget(local_context.unwrap_or(8192)),
        |kib| {
            let limit = options
                .fragment_limit_kib
                .unwrap_or_else(|| options.preset.max_fragment_kib(local_context.is_none()))
                .clamp(1, 32);
            let requested = usize::from(kib.clamp(1, limit)) * 1024;
            if options.fragment_limit_kib.is_some() {
                requested
            } else {
                local_context.map_or(requested, |context| requested.min(fragment_budget(context)))
            }
        },
    );
    let revisiting = scope.previous_source.is_some();
    let balanced_parts = options.fragmentation == FragmentationMode::SemanticBalanced;
    let recover_coverage = balanced_parts && options.preset != AnalysisPreset::Quick;
    let review_batch = match (options.preset, revisiting, options.review_batch) {
        (AnalysisPreset::Quick, false, _) => usize::MAX,
        (_, _, Some(size)) => size.clamp(1, 64),
        (AnalysisPreset::Detailed, _, None) => 4,
        _ => 8,
    };
    let chunks = match options.fragmentation {
        FragmentationMode::Fixed => scenes::split(body, budget, &scope.paragraphs),
        FragmentationMode::Semantic => scenes::split_semantic(body, budget, &scope.paragraphs),
        FragmentationMode::SemanticDynamicProgramming => scenes::split_semantic_with(
            body,
            budget,
            &scope.paragraphs,
            scenes::SemanticAlgorithm::DynamicProgramming,
        ),
        FragmentationMode::SemanticEntities => scenes::split_semantic_with(
            body,
            budget,
            &scope.paragraphs,
            scenes::SemanticAlgorithm::EntityDynamicProgramming,
        ),
        FragmentationMode::SemanticEnsemble => scenes::split_semantic_with(
            body,
            budget,
            &scope.paragraphs,
            scenes::SemanticAlgorithm::Ensemble,
        ),
        FragmentationMode::SemanticBalanced => scenes::split_balanced(body, budget, &scope.paragraphs),
    };
    if chunks.iter().all(|part| part.passages.is_empty()) {
        return Err("В выбранных главах нет текста.".into());
    }
    let chapter_headings = scenes::chapter_headings(body);
    let project = world.map(ProjectContext::new);
    let compact = local_context.is_some_and(|context| context < 8192);
    let templates = StageTemplates::new(prompts, revisiting, balanced_parts, options.preset);
    let mut draft = AnalysisDraft::new();
    let mut names = HashMap::<(String, String, Option<u32>), usize>::new();
    let mut local_aliases = HashMap::<String, String>::new();
    let mut ambiguous_aliases = HashSet::<String>::new();
    let mut facts_by_owner = HashMap::<String, Vec<usize>>::new();
    let mut links = HashSet::new();
    let mut discarded = 0;
    // Catalog extraction uses the source fragment and the saved project snapshot.
    // Chronology also sees the entries produced by earlier fragments.
    let prepare = |part: &ScenePart<'_>| {
        let passages = &part.passages;
        let mut targets = passages.iter().filter(|line| line.mode == "target");
        let anchor = scope
            .previous_source
            .as_deref()
            .zip(targets.next().map(|first| {
                first.paragraph
                    ..=targets
                        .next_back()
                        .map_or(first.paragraph, |last| last.paragraph)
            }));
        let project_cards = project.as_ref().map_or_else(Vec::new, |project| {
            project.select(
                passages.iter().map(|line| line.text),
                if compact {
                    3
                } else if revisiting {
                    10
                } else {
                    6
                },
                anchor,
            )
        });
        let mut base = json!({"source_id": SOURCE_KEY, "paragraphs": passages, "language": language.label(),
                "scene": part.scene, "ends_scene": part.ends_scene});
        if balanced_parts {
            let ranges = if options.preset == AnalysisPreset::Quick {
                scenes::quick_coverage_ranges(passages)
            } else {
                scenes::coverage_ranges(passages).map(Vec::from)
            };
            if let Some(ranges) = ranges {
                base["coverage_ranges"] = json!(ranges);
            }
            if options.preset == AnalysisPreset::Quick {
                let interior_quotes = scenes::quick_interior_quotes(passages);
                if !interior_quotes.is_empty() {
                    base["interior_quotes"] = json!(interior_quotes);
                }
                if let Some(quote) = scenes::quick_boundary_quote(part) {
                    base["boundary_quote"] = json!(quote);
                }
                let dialogue_quotes = scenes::quick_dialogue_quotes(passages);
                if !dialogue_quotes.is_empty() {
                    base["dialogue_quotes"] = json!(dialogue_quotes);
                }
            }
        }
        if let Some(world) = world {
            let tags: Vec<_> = world
                .tags
                .iter()
                .filter(|tag| {
                    passages.iter().any(|line| contains_name(line.text, tag))
                        || project_cards
                            .iter()
                            .any(|card| card.record.tags.contains(tag))
                })
                .take(12)
                .collect();
            if !tags.is_empty() {
                base["project_tags"] = json!(tags);
            }
        }
        if !project_cards.is_empty() {
            if let Some(project) = &project {
                let (cards, relations) = project.payload(&project_cards, compact);
                base["project_cards"] = cards;
                base["project_relations"] = relations;
            }
        }
        (base, project_cards)
    };
    let mut prefetched_catalogs =
        (options.preset == AnalysisPreset::Quick && !revisiting && infer.parallel_slots() > 2)
            .then(std::collections::VecDeque::new);
    let mut prefetched: Option<((Value, Vec<&ProjectCard>), Result<Value, String>)> = None;
    for (index, part) in chunks.iter().enumerate() {
        let passages = &part.passages;
        let fragment = (index + 1, chunks.len());
        let (base, project_cards, catalog) = if let Some(queue) = prefetched_catalogs.as_mut() {
            queue.pop_front().unwrap_or_else(|| {
                let (base, project_cards) = prepare(part);
                let catalog =
                    infer.complete(templates.request(PromptStage::Catalog, &base, fragment));
                (base, project_cards, catalog)
            })
        } else {
            match prefetched.take() {
                Some((prepared, catalog)) => (prepared.0, prepared.1, catalog),
                None => {
                    let prepared = prepare(part);
                    let catalog = infer.complete(templates.request(
                        PromptStage::Catalog,
                        &prepared.0,
                        fragment,
                    ));
                    (prepared.0, prepared.1, catalog)
                }
            }
        };
        let catalog = catalog?;
        push_notes(&mut draft.notes, &catalog, passages);
        let mut cards = Vec::<String>::new();
        let fact_start = draft.packet.facts.len();
        let tag_start = draft.packet.tags.len();
        for raw in array(&catalog, "cards")? {
            let Ok(card) = serde_json::from_value::<Card>(raw.clone()) else {
                discarded += 1;
                continue;
            };
            if card.kind == Kind::Event || !fits(&card.title, 120) {
                discarded += 1;
                continue;
            }
            let mut claims = Vec::new();
            for fact in card.facts.into_iter().take(6) {
                let evidence: Vec<_> = fact
                    .evidence
                    .into_iter()
                    .filter_map(|quote| quote.checked(passages))
                    .collect();
                if evidence.is_empty() || !fits(&fact.field, 80) || !fits(&fact.value, 1200) {
                    discarded += 1;
                    continue;
                }
                let attributed_to = fact.attributed_to.filter(|name| fits(name, 120));
                if fact.status == ClaimStatus::Attributed && attributed_to.is_none() {
                    discarded += 1;
                    continue;
                }
                claims.push(Claim {
                    questions: vec![],
                    period: None,
                    field: fact.field.trim().to_owned(),
                    value: fact.value.trim().to_owned(),
                    status: fact.status,
                    attributed_to,
                    time: fact.time.filter(|time| fits(time, 160)),
                    evidence,
                });
            }
            if claims.is_empty() {
                continue;
            }
            let evidence: Vec<_> = claims
                .iter()
                .flat_map(|claim| claim.evidence.iter().cloned())
                .collect();
            let mut entry = entry(card.kind, card.title.trim(), String::new(), evidence);
            let descriptive = entry.kind == Kind::Character
                && (card.descriptive || quality::descriptive_identity(&entry.title));
            entry.aliases = card
                .aliases
                .into_iter()
                .filter(|alias| {
                    fits(alias, 120)
                        && catalog_key(alias) != catalog_key(&entry.title)
                        && !quality::descriptive_identity(alias)
                        && entry.evidence.iter().any(|excerpt| {
                            contains_name(&excerpt.quote, alias)
                                && passages.iter().any(|line| {
                                    line.mode == "target"
                                        && line.paragraph == excerpt.paragraph
                                        && line.text.contains(&excerpt.quote)
                                        && contains_name(line.text, &entry.title)
                                        && !line.text.contains('?')
                                })
                        })
                })
                .take(8)
                .collect();
            entry
                .aliases
                .retain(|alias| !conflicting_project_alias(entry.kind, alias, &claims, world));
            let mut matches = project.as_ref().map_or_else(Vec::new, |project| {
                project.matching(entry.kind, &entry.title, &entry.aliases)
            });
            let implied = card.existing_id.as_deref().and_then(|key| {
                project_cards
                    .iter()
                    .copied()
                    .find(|card| card.key == key && card.record.kind == entry.kind)
            });
            let key = if matches.len() == 1
                && !descriptive
                && card.existing_id.as_deref() == Some(matches[0].key.as_str())
                && project.as_ref().is_some_and(|project| {
                    !project.matching(entry.kind, &entry.title, &[]).is_empty()
                })
                && entry
                    .evidence
                    .iter()
                    .any(|proof| contains_name(&proof.quote, &entry.title))
            {
                register_reference(&mut draft, matches[0], &entry.evidence[0]);
                matches[0].key.clone()
            } else {
                if let Some(implied) =
                    implied.filter(|implied| !matches.iter().any(|card| card.key == implied.key))
                {
                    matches.push(implied);
                }
                let proof = entry.evidence[0].clone();
                let key = remember(entry, descriptive, &mut draft, &mut names);
                if !matches.is_empty() {
                    draft.offer_choices(&key, &proof, &matches);
                }
                key
            };
            if let Some(model_key) = card.key.filter(|key| fits(key, 120)) {
                if local_aliases
                    .get(&model_key)
                    .is_some_and(|existing| existing != &key)
                {
                    local_aliases.remove(&model_key);
                    ambiguous_aliases.insert(model_key);
                } else if !ambiguous_aliases.contains(&model_key) {
                    local_aliases.insert(model_key, key.clone());
                }
            }
            let owner_facts = facts_by_owner.entry(key.clone()).or_default();
            for claim in claims {
                if revisiting
                    && already_known_claim(&draft, owner_facts, &project_cards, &key, &claim)
                {
                    continue;
                }
                if !owner_facts
                    .iter()
                    .any(|&index| draft.packet.facts[index].claim == claim)
                {
                    owner_facts.push(draft.packet.facts.len());
                    let fact_key = format!("fact-{}", draft.packet.facts.len() + 1);
                    draft.packet.facts.push(ReviewedFact {
                        key: fact_key,
                        record_key: key.clone(),
                        claim,
                    });
                }
            }
            add_tags(&mut draft.packet.tags, &key, card.tags, passages, world);
            cards.push(key);
        }
        discard_conflicting_aliases(&mut draft, world);
        let mut current = HashSet::new();
        let current_records = cards
            .iter()
            .filter_map(|key| proposal_index(key, "card-"))
            .filter(|&index| current.insert(index))
            .map(|index| &draft.packet.records[index])
            .collect::<Vec<_>>();
        let prior_records = draft
            .packet
            .records
            .iter()
            .enumerate()
            .rev()
            .filter(|(index, entry)| {
                !current.contains(index)
                    && (entry.kind == Kind::Event
                        || std::iter::once(&entry.title)
                            .chain(&entry.aliases)
                            .any(|name| {
                                passages.iter().any(|line| {
                                    super::project_context::mentions_name_part(line.text, name)
                                })
                            }))
            })
            .map(|(_, entry)| entry);
        let references: Vec<_> = current_records.into_iter()
            .chain(prior_records)
            .take(20)
            .map(|entry| {
                let model_key = local_aliases
                    .iter()
                    .find(|(_, actual)| actual.as_str() == entry.key.as_str())
                    .map(|(model, _)| model);
                json!({"key":entry.key,"title":entry.title,"kind":entry.kind,"aliases":entry.aliases,"model_key":model_key})
            })
            .chain(project_cards.iter().filter(|entry| {
                !cards.iter().filter_map(|key| draft.identity_choices.get(key))
                    .flatten().any(|option| option.record_id == entry.record.id)
                    && (entry.record.kind != Kind::Character || !quality::descriptive_identity(&entry.record.title))
            }).map(|entry| {
                json!({"key":entry.key,"title":entry.record.title,"kind":entry.record.kind,"origin":"project"})
            })).chain(draft.packet.references.iter()
                .filter(|entry| cards.contains(&entry.key) && !project_cards.iter().any(|card| card.key == entry.key))
                .map(|entry| json!({"key":entry.key,"title":entry.title,"kind":entry.kind,"origin":"project"})))
            .collect();
        let mut stage_input = base.clone();
        stage_input["cards"] = json!(references);
        let chronology = templates.request(PromptStage::Chronology, &stage_input, fragment);
        let next_part = ((review_batch == usize::MAX || balanced_parts)
            && infer.parallel_requests()
            && prefetched_catalogs.is_none())
        .then(|| chunks.get(index + 1))
        .flatten();
        let mut timeline = if let Some(queue) = prefetched_catalogs.as_mut() {
            let slots = infer.parallel_slots().min(4);
            let queued = queue.len();
            let mut additional = Vec::new();
            while queued + additional.len() < slots - 1
                && index + 1 + queued + additional.len() < chunks.len()
            {
                let next_index = index + 1 + queued + additional.len();
                additional.push((next_index, prepare(&chunks[next_index])));
            }
            let mut requests = vec![chronology];
            requests.extend(additional.iter().map(|(next_index, (base, _))| {
                templates.request(PromptStage::Catalog, base, (*next_index + 1, chunks.len()))
            }));
            let mut results = infer.complete_group(requests).into_iter();
            let timeline = results.next().expect("the chronology request is first");
            for ((_, (base, project_cards)), result) in additional.into_iter().zip(results) {
                queue.push_back((base, project_cards, result));
            }
            timeline?
        } else if let Some(next_part) = next_part {
            let prepared = prepare(next_part);
            let next_catalog =
                templates.request(PromptStage::Catalog, &prepared.0, (index + 2, chunks.len()));
            let [timeline, catalog] = infer.complete_pair([chronology, next_catalog]);
            prefetched = Some((prepared, catalog));
            timeline?
        } else {
            infer.complete(chronology)?
        };
        let tail = (revisiting || options.preset != AnalysisPreset::Quick)
            .then(|| uncovered_tail(part, &timeline)).flatten();
        let mut gaps: Vec<_> = recover_coverage
            .then(|| uncovered_middle(passages, &timeline)).flatten().into_iter().collect();
        if let Some((first, last)) = tail {
            gaps.push(first..=last);
        }
        if let Some(first_gap) = gaps.first() {
            let mut followup = stage_input.clone();
            followup["focus"] = json!(if recover_coverage { "coverage_gaps" } else { "scene_outcome" });
            followup["existing_events"] = json!(array(&timeline, "events")
                .ok()
                .into_iter()
                .flatten()
                .map(|event| json!({"title":event["title"],"summary":event["summary"]}))
                .collect::<Vec<_>>());
            followup["outcome_target_from"] = json!(first_gap.start());
            let in_gap = |paragraph| gaps.iter().any(|gap| gap.contains(&paragraph));
            let passages_for_followup: Vec<_> = passages.iter().filter_map(|line| {
                if in_gap(line.paragraph) {
                    return Some(*line);
                }
                if recover_coverage && !gaps.iter().any(|range| {
                    (range.start().saturating_sub(2)..=range.end().saturating_add(2))
                        .contains(&line.paragraph)
                }) {
                    return None;
                }
                Some(Passage { mode: "context", ..*line })
            }).collect();
            followup["paragraphs"] = json!(passages_for_followup);
            if recover_coverage {
                followup["coverage_ranges"] = json!(gaps.iter()
                    .map(|gap| [*gap.start(), *gap.end()]).collect::<Vec<_>>());
            }
            match infer.complete(templates.request(PromptStage::Chronology, &followup, fragment)) {
                Ok(recovery) => recover_outcome(&mut timeline, &recovery, passages, &gaps, recover_coverage),
                Err(error) => draft.notes.push(format!(
                    "Проверка пропусков в сцене {} завершилась ошибкой. {error}",
                    part.scene
                )),
            }
        }
        if options.relation_pass {
            let mut focused = stage_input.clone();
            focused["focus"] = json!("relationships");
            focused["existing_events"] = timeline["events"].clone();
            focused["existing_relations"] = timeline["relations"].clone();
            match infer.complete(templates.request(PromptStage::Chronology, &focused, fragment)) {
                Ok(additional) => {
                    for field in ["relations", "review_notes"] {
                        if let (Some(target), Some(source)) =
                            (timeline[field].as_array_mut(), additional[field].as_array())
                        {
                            target.extend(source.iter().cloned());
                        }
                    }
                }
                Err(error) => draft.notes.push(format!(
                    "Дополнительный разбор связей сцены {} завершился ошибкой. {error}",
                    part.scene
                )),
            }
        }
        push_notes(&mut draft.notes, &timeline, passages);
        let mut known: HashMap<String, (String, Kind)> = references
            .iter()
            .filter_map(|value| {
                let key = value["key"].as_str()?.to_owned();
                let kind = serde_json::from_value(value["kind"].clone()).ok()?;
                let mut mappings = vec![(key.clone(), (key.clone(), kind))];
                if let Some(alias) = value["model_key"]
                    .as_str()
                    .filter(|alias| !ambiguous_aliases.contains(*alias))
                {
                    mappings.push((alias.to_owned(), (key, kind)));
                }
                Some(mappings)
            })
            .flatten()
            .fold(HashMap::new(), |mut known, (key, value)| {
                known.entry(key).or_insert(value);
                known
            });
        let mut anchors = Vec::new();
        let mut event_participants = HashMap::new();
        let mut participant_evidence = Vec::new();
        for raw in array(&timeline, "events")? {
            let Ok(event) = serde_json::from_value::<Event>(raw.clone()) else {
                discarded += 1;
                continue;
            };
            let evidence: Vec<_> = event
                .evidence
                .into_iter()
                .filter_map(|quote| quote.checked(passages))
                .collect();
            if evidence.is_empty()
                || !event_outline(&event.key, &event.title, &event.summary)
                || known.contains_key(&event.key)
            {
                discarded += 1;
                continue;
            }
            let time = event.time.unwrap_or_default();
            let time_order = time
                .order
                .or_else(|| match time.label.as_deref() {
                    Some(label) => super::temporal::relative_order(label),
                    None => super::temporal::relative_order(&event.summary),
                });
            let mut entry = entry(Kind::Event, event.title.trim(), event.summary, evidence);
            if options.preset == AnalysisPreset::Quick
                && !tentative(&entry.summary)
                && !reported_qualification(&entry.summary)
            {
                if let Some(excerpt) = entry
                    .evidence
                    .iter()
                    .find(|excerpt| reported_qualification(&excerpt.quote))
                {
                    entry
                        .properties
                        .insert("Оговорка в источнике".into(), excerpt.quote.clone());
                }
            }
            if let Some(status) = event.status.filter(|scope| *scope != ClaimStatus::Stated) {
                entry
                    .properties
                    .insert("Статус сведений".into(), status.label().into());
            }
            if let Some(speaker) = event.attributed_to.as_ref().filter(|name| fits(name, 120)) {
                entry
                    .properties
                    .insert("Источник сообщения".into(), speaker.clone());
            }
            entry.year = time.calendar_year.filter(|year| {
                entry
                    .evidence
                    .iter()
                    .any(|excerpt| has_number(&excerpt.quote, *year as i64))
            });
            entry.chapter = chapter_headings
                .range(..=entry.evidence[0].paragraph)
                .next_back()
                .map(|(_, chapter)| *chapter);
            if entry.year != time.calendar_year
                || time.chapter.is_some_and(|chapter| entry.chapter != Some(chapter))
            {
                draft.notes.push(format!(
                    "«{}» — предложенный год или номер главы не виден в приведённых цитатах.",
                    entry.title
                ));
            }
            entry.time_label = time
                .label
                .filter(|label| fits(label, 240))
                .unwrap_or_default();
            let unsupported_year = time
                .calendar_year
                .or_else(|| super::temporal::years(&entry.time_label).map(|(year, _, _)| year));
            if let Some(year) = unsupported_year.filter(|year| {
                !entry
                    .evidence
                    .iter()
                    .any(|proof| has_number(&proof.quote, *year as i64))
            }) {
                entry
                    .properties
                    .insert(UNVERIFIED_YEAR.into(), year.to_string());
            }
            let proof = entry.evidence[0].clone();
            if let Some(prior) = project_cards.iter().find(|saved| {
                revisiting
                    && saved.record.kind == Kind::Event
                    && saved.record.source_id == scope.previous_source
                    && entry
                        .evidence
                        .iter()
                        .any(|excerpt| Some(excerpt.paragraph) == saved.record.source_paragraph)
                    && catalog_key(&saved.record.title) == catalog_key(&entry.title)
            }) {
                register_reference(&mut draft, prior, &proof);
                let key = prior.key.clone();
                let owner_facts = facts_by_owner.entry(key.clone()).or_default();
                if let Some(value) = event.clarification.filter(|value| fits(value, 1200)) {
                    let claim = Claim {
                        questions: vec![],
                        period: None,
                        field: "Уточнение события".into(),
                        value,
                        status: event.status.unwrap_or(ClaimStatus::Stated),
                        attributed_to: event.attributed_to.clone().filter(|text| fits(text, 120)),
                        time: None,
                        evidence: entry.evidence,
                    };
                    if (claim.status != ClaimStatus::Attributed || claim.attributed_to.is_some())
                        && !already_known_claim(&draft, owner_facts, &project_cards, &key, &claim)
                    {
                        owner_facts.push(draft.packet.facts.len());
                        let fact_key = format!("fact-{}", draft.packet.facts.len() + 1);
                        draft.packet.facts.push(ReviewedFact {
                            key: fact_key,
                            record_key: key.clone(),
                            claim,
                        });
                    }
                }
                add_tags(&mut draft.packet.tags, &key, event.tags, passages, world);
                known.insert(event.key, (key, Kind::Event));
                continue;
            }
            let possible_match = project_cards.iter().copied().find(|saved| {
                revisiting
                    && saved.record.kind == Kind::Event
                    && event.existing_id.as_deref() == Some(saved.key.as_str())
                    && saved.record.source_id == scope.previous_source
                    && entry
                        .evidence
                        .iter()
                        .any(|excerpt| Some(excerpt.paragraph) == saved.record.source_paragraph)
            });
            let key = remember(entry, true, &mut draft, &mut names);
            if let Some(prior) = possible_match {
                draft.offer_choices(&key, &proof, &[prior]);
            }
            if event
                .status
                .is_none_or(|status| status == ClaimStatus::Stated)
            {
                participant_evidence.push((key.clone(), proof));
            }
            add_tags(&mut draft.packet.tags, &key, event.tags, passages, world);
            event_participants.insert(key.clone(), event.participants);
            if let Some((relative, order)) = time.relative_to.zip(time_order) {
                anchors.push((key.clone(), relative, order));
            }
            known.insert(event.key, (key.clone(), Kind::Event));
            cards.push(key);
        }
        for (key, relative, order) in anchors {
            if let Some((anchor, Kind::Event)) =
                known.get(&relative).filter(|(anchor, _)| anchor != &key)
            {
                if !cycle(&draft.packet.records, &key, anchor) {
                    if let Some(event) = proposal_index(&key, "card-")
                        .and_then(|index| draft.packet.records.get_mut(index))
                    {
                        if event.relative.is_none() {
                            let proof = event.evidence[0].clone();
                            event.relative = Some(RelativeEvidence {
                                key: anchor.clone(),
                                order,
                            });
                            if let Some(entry) =
                                project_cards.iter().find(|entry| &entry.key == anchor)
                            {
                                register_reference(&mut draft, entry, &proof);
                            }
                        }
                    }
                    continue;
                }
            }
            draft.notes.push("Одну из относительных дат нужно проверить: опорное событие не определено или образует цикл.".into());
        }
        let first = draft.packet.relations.len();
        let boundary = |key: &str| {
            known
                .get(key)
                .filter(|(_, kind)| *kind == Kind::Event)
                .map(|(key, _)| key.clone())
        };
        for raw in array(&timeline, "relations")? {
            let Ok(edge) = serde_json::from_value::<Edge>(raw.clone()) else {
                discarded += 1;
                continue;
            };
            let Some(((from, _), (to, _))) = known.get(&edge.from).zip(known.get(&edge.to)) else {
                discarded += 1;
                continue;
            };
            let Some(evidence) = edge
                .evidence
                .into_iter()
                .find_map(|quote| quote.checked(passages))
            else {
                discarded += 1;
                continue;
            };
            let label = edge.label.trim();
            if from == to || !fits(label, 80) {
                discarded += 1;
                continue;
            }
            let start = edge.start.as_deref().and_then(boundary);
            let end = edge.end.as_deref().and_then(boundary);
            if (edge.start.is_some() && start.is_none())
                || (edge.end.is_some() && end.is_none())
                || start.is_some() && start == end
            {
                draft.notes.push(format!(
                    "Связь «{label}» требует ручной проверки границ времени."
                ));
                continue;
            }
            let (left, right) = if edge.directed || from < to {
                (from, to)
            } else {
                (to, from)
            };
            let dedup = (
                left.clone(),
                right.clone(),
                catalog_key(label),
                edge.directed,
                start.clone(),
                end.clone(),
                evidence.paragraph,
            );
            if !links.insert(dedup) {
                continue;
            }
            for key in [Some(from), Some(to), start.as_ref(), end.as_ref()]
                .into_iter()
                .flatten()
            {
                if let Some(entry) = project_cards.iter().find(|entry| &entry.key == key) {
                    register_reference(&mut draft, entry, &evidence);
                }
            }
            let key = AnalysisDraft::relation_key(draft.packet.relations.len());
            if edge.observed_at.is_some() && start.is_none() {
                draft.review.insert(
                    key.clone(),
                    "Связь наблюдается в названный момент. Начало не установлено.".into(),
                );
            }
            draft.packet.relations.push(ReviewedRelation {
                period: edge
                    .observed_at
                    .as_ref()
                    .and_then(|k| known.get(k))
                    .map(|(key, _)| super::encyclopedia::Period {
                        observation: Some(key.clone()),
                        ..Default::default()
                    }),
                from: from.clone(),
                to: to.clone(),
                label: label.to_owned(),
                directed: edge.directed,
                start,
                end_unknown: end.is_none() && edge.end_status != "ongoing",
                end,
                evidence,
            });
        }
        let participation_start = draft.packet.relations.len();
        let mut participation = HashSet::new();
        for (event, proof) in participant_evidence {
            for (person, kind) in event_participants[&event]
                .iter()
                .filter_map(|id| known.get(id))
            {
                if *kind != Kind::Character
                    || !participation.insert((person.clone(), event.clone()))
                    || draft.packet.relations[first..].iter().any(|edge| {
                        (&edge.from == person && edge.to == event)
                            || (edge.from == event && &edge.to == person)
                    })
                {
                    continue;
                }
                if let Some(card) = project_cards.iter().find(|card| card.key == *person) {
                    register_reference(&mut draft, card, &proof);
                }
                draft.packet.relations.push(ReviewedRelation {
                    period: None,
                    from: person.clone(),
                    to: event.clone(),
                    label: if matches!(language, AnalysisLanguage::English) {
                        "Participates in".into()
                    } else if matches!(language, AnalysisLanguage::Russian)
                        || proof
                            .quote
                            .chars()
                            .any(|character| ('А'..='я').contains(&character))
                    {
                        "Участвует в".into()
                    } else {
                        "Participates in".into()
                    },
                    directed: true,
                    start: None,
                    end: None,
                    end_unknown: true,
                    evidence: proof.clone(),
                });
            }
        }
        let title = |key: &str| {
            proposal_index(key, "card-")
                .and_then(|index| draft.packet.records.get(index))
                .map(|record| record.title.as_str())
                .or_else(|| draft.reference(key).map(|record| record.title.as_str()))
        };
        let mut card_indices: Vec<_> = cards
            .iter()
            .filter_map(|key| proposal_index(key, "card-"))
            .collect();
        card_indices.sort_unstable();
        card_indices.dedup();
        let candidates: Vec<_> = draft.packet.facts[fact_start..].iter()
            .map(|fact| {
                let tracked = draft.reference(&fact.record_key)
                    .and_then(|reference| project.as_ref()?.card(&reference.record_id))
                    .map(|card| card.record);
                let normalized_field = catalog_key(&fact.claim.field);
                let known_values: Vec<_> = tracked.into_iter()
                    .flat_map(|record| record.facts.iter().map(|item| &item.claim)
                        .filter(|claim| catalog_key(&claim.field) == normalized_field && claim.value != fact.claim.value)
                        .map(Claim::description)
                        .chain(record.properties.iter().filter(|(field, value)|
                            catalog_key(field) == normalized_field && **value != fact.claim.value)
                            .map(|(field, value)| format!("{field} — {value}"))))
                    .take(3).collect();
                json!({"key":fact.key,"kind":"fact","subject":title(&fact.record_key),"subject_key":fact.record_key,
                    "field":fact.claim.field,"value":fact.claim.value,"status":fact.claim.status,
                    "attributed_to":fact.claim.attributed_to,"time":fact.claim.time,
                    "earlier_values":known_values,"evidence":review_evidence(&fact.claim.evidence, passages)})
            })
            .chain(card_indices.into_iter().map(|index| &draft.packet.records[index]).map(|entry| {
                let participants: Vec<_> = event_participants.get(&entry.key).into_iter().flatten()
                    .filter_map(|id| title(known.get(id).map_or(id.as_str(), |(key, _)| key))).collect();
                json!({"key":entry.key,"title":entry.title,"kind":entry.kind,
                    "summary":entry.summary,"participants":participants,"properties":entry.properties,
                    "aliases":entry.aliases,
                    "evidence":review_evidence(&entry.evidence, passages),
                    "time":entry.time_label,"year":entry.year,"chapter":entry.chapter,
                    "relative":entry.relative.as_ref().map(|anchor| json!({"event":title(&anchor.key),"order":anchor.order}))})
            }))
            .chain(draft.packet.relations[first..].iter().enumerate().map(|(index, entry)| {
                let index = first + index;
                let key = AnalysisDraft::relation_key(index);
                json!({"key":key,"kind":"relation","from":title(&entry.from),
                    "to":title(&entry.to),"label":entry.label,"directed":entry.directed,
                    "start":entry.start.as_deref().and_then(title),"end":entry.end.as_deref().and_then(title),
                    "end_unknown":entry.end_unknown,"participation_candidate":index >= participation_start,
                    "evidence":review_evidence(std::slice::from_ref(&entry.evidence), passages)})
            }))
            .chain(draft.packet.tags[tag_start..].iter().map(|tag| json!({
                "key":tag.key,"kind":"tag","subject":title(&tag.record_key),"name":tag.name,
                "evidence":review_evidence(std::slice::from_ref(&tag.evidence), passages),
            }))).collect();
        let review_subjects: BTreeMap<_, _> =
            if review_batch != usize::MAX && draft.packet.facts.len() > fact_start {
                cards
                    .iter()
                    .filter_map(|key| {
                        let record = draft.packet.records.get(proposal_index(key, "card-")?)?;
                        (record.kind != Kind::Event).then(|| {
                            (
                                key.clone(),
                                ReviewSubject {
                                    title: record.title.clone(),
                                    aliases: record.aliases.clone(),
                                },
                            )
                        })
                    })
                    .chain(
                        project_cards
                            .iter()
                            .filter(|card| card.record.kind != Kind::Event)
                            .map(|card| {
                                (
                                    card.key.clone(),
                                    ReviewSubject {
                                        title: card.record.title.clone(),
                                        aliases: card
                                            .record
                                            .aliases
                                            .iter()
                                            .take(4)
                                            .map(|name| clip(name, 70))
                                            .collect(),
                                    },
                                )
                            }),
                    )
                    .chain(cards.iter().filter_map(|key| {
                        let reference = draft.reference(key)?;
                        let record = project.as_ref()?.card(&reference.record_id)?.record;
                        (record.kind != Kind::Event).then(|| {
                            (
                                key.clone(),
                                ReviewSubject {
                                    title: record.title.clone(),
                                    aliases: record
                                        .aliases
                                        .iter()
                                        .take(4)
                                        .map(|name| clip(name, 70))
                                        .collect(),
                                },
                            )
                        })
                    }))
                    .collect()
            } else {
                BTreeMap::new()
            };
        let mut review_base = base;
        if let Some(input) = review_base.as_object_mut() {
            input.remove("coverage_ranges");
            input.remove("interior_quotes");
            input.remove("boundary_quote");
            input.remove("dialogue_quotes");
        }
        if !review_subjects.is_empty() {
            review_base["review_subjects"] = json!(review_subjects);
        }
        let mut repairs = Vec::new();
        let batches: Vec<Vec<Value>> = if options.review_mixed && review_batch != usize::MAX {
            let mut ordinary = Vec::new();
            let mut sensitive = Vec::new();
            for candidate in &candidates {
                if matches!(candidate["kind"].as_str(), Some("relation" | "tag")) {
                    sensitive.push(candidate.clone());
                } else {
                    ordinary.push(candidate.clone());
                }
            }
            ordinary
                .chunks(review_batch.saturating_mul(2))
                .map(<[_]>::to_vec)
                .chain(sensitive.chunks(review_batch).map(<[_]>::to_vec))
                .collect()
        } else {
            candidates.chunks(review_batch).map(<[_]>::to_vec).collect()
        };
        let mut batches = batches.iter();
        while let Some(batch) = batches.next() {
            if review_batch == usize::MAX {
                for candidate in batch {
                    if let Some(key) = candidate["key"].as_str() {
                        if requires_review(candidate) {
                            draft.rejected.insert(key.into());
                        }
                        if let Some(issue) = stated_fact_issue(candidate, passages) {
                            draft.review.insert(key.into(), issue.into());
                        }
                    }
                }
                continue;
            }
            let mut group = vec![batch];
            let slots = infer.parallel_slots().min(4);
            if slots > 1 {
                group.extend(batches.by_ref().take(slots - 1));
            }
            let inputs: Vec<_> = group
                .iter()
                .map(|batch| {
                    let mut input = review_base.clone();
                    input["candidates"] = json!(batch);
                    input
                })
                .collect();
            let requests: Vec<_> = inputs
                .iter()
                .map(|input| templates.request(PromptStage::Review, input, fragment))
                .collect();
            let results = infer.complete_group(requests);
            for (batch, result) in group.into_iter().zip(results) {
                let output = match result {
                    Ok(review) => review,
                    Err(error) => {
                        draft.notes.push(format!(
                            "Проверка фрагмента {} завершилась ошибкой. {error}",
                            index + 1
                        ));
                        Value::Null
                    }
                };
                apply_review(&mut draft.review, batch, &output, passages);
                if let Some(issues) = output["unresolved"].as_array() {
                    for issue in issues {
                        if let Some(question) =
                            issue["question"].as_str().filter(|text| fits(text, 400))
                        {
                            if issue["candidate_keys"].as_array().is_some_and(|keys| {
                                keys.iter()
                                    .any(|key| batch.iter().any(|item| item["key"] == *key))
                            }) && !draft.notes.iter().any(|note| note == question)
                            {
                                draft.notes.push(question.into());
                            }
                        }
                    }
                }
                for candidate in batch {
                    let key = candidate["key"].as_str().unwrap_or_default();
                    let checked = decision_for(&output, key);
                    let decision = checked.and_then(|entry| entry["decision"].as_str());
                    if decision == Some("reject")
                        || wrong_subject(candidate, checked)
                        || (requires_review(candidate) && !verified(candidate, checked, passages))
                    {
                        draft.rejected.insert(key.into());
                    }
                    if matches!(decision, Some("needs_review" | "reject")) {
                        if let Some(revision) = checked.and_then(|decision| {
                            Revision::proposed(
                                candidate,
                                decision,
                                passages,
                                &draft,
                                &review_subjects,
                            )
                        }) {
                            if revision.0.changes_subject() {
                                draft.rejected.insert(key.into());
                                draft.review.entry(key.into()).or_default().push_str(
                                    "\nИсходное сведение отклонено до подтверждения нового владельца.",
                                );
                            }
                            repairs.push(revision);
                        }
                    }
                }
            }
        }
        if !repairs.is_empty() {
            review_base["focus"] = json!("check_revisions");
            let mut repairs = repairs.into_iter();
            loop {
                let batch: Vec<_> = repairs.by_ref().take(review_batch).collect();
                if batch.is_empty() {
                    break;
                }
                review_base["candidates"] =
                    json!(batch.iter().map(|(_, item)| item).collect::<Vec<_>>());
                match infer.complete(templates.request(PromptStage::Review, &review_base, fragment))
                {
                    Ok(output) => {
                        for (revision, candidate) in batch {
                            let key = candidate["key"].as_str().unwrap_or_default();
                            if verified(&candidate, decision_for(&output, key), passages) {
                                let message = if let Err(message) =
                                    revision.apply(&mut draft, &project_cards, &mut facts_by_owner)
                                {
                                    message
                                } else {
                                    draft.rejected.remove(key);
                                    "Предложение исправлено после повторной сверки цитаты."
                                };
                                draft.review.insert(key.into(), message.into());
                            }
                        }
                    }
                    Err(error) => draft.notes.push(format!(
                        "Не удалось перепроверить исправления модели. {error}"
                    )),
                }
            }
        }
        for item in &candidates {
            if let (Some(key), Some(values)) =
                (item["key"].as_str(), item["earlier_values"].as_array())
            {
                let subject_unchanged = proposal_index(key, "fact-")
                    .and_then(|index| draft.packet.facts.get(index))
                    .is_some_and(|fact| item["subject_key"] == fact.record_key);
                if !values.is_empty() && subject_unchanged {
                    let values = values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|value| clip(value, 160))
                        .collect::<Vec<_>>()
                        .join("\n");
                    draft
                        .review
                        .entry(key.to_owned())
                        .or_default()
                        .push_str(&format!("\nСохранённые значения того же поля\n{values}"));
                }
            }
        }
    }
    if options.relation_global {
        super::graph::reconcile(
            &mut draft,
            &chunks,
            language,
            |stage, prompt, input, schema, index, total| {
                infer.complete(InferenceRequest {
                    stage,
                    prompt,
                    input,
                    schema,
                    index,
                    total,
                })
            },
        );
    }
    if discarded > 0 {
        draft.notes.push(format!("Число пропущенных предложений с неполной структурой, цитатой или участниками — {discarded}."));
    }
    if draft.packet.records.is_empty()
        && draft.packet.relations.is_empty()
        && draft.packet.facts.is_empty()
    {
        draft
            .notes
            .push("Модель не предложила записей с проверяемыми цитатами.".into());
    }
    if let Some(world) = world {
        draft.match_project(world);
    }
    Ok(draft)
}

pub fn reconcile_graph_with_inference(
    body: &str,
    language: AnalysisLanguage,
    scope: &AnalysisScope,
    draft: &mut AnalysisDraft,
    infer: &mut impl AnalysisInference,
) -> Result<(), String> {
    let chunks = scenes::split(body, MAX_FRAGMENT_BYTES, &scope.paragraphs);
    if chunks.iter().all(|part| part.passages.is_empty()) {
        return Err("В выбранных главах нет текста.".into());
    }
    super::graph::reconcile(
        draft,
        &chunks,
        language,
        |stage, prompt, input, schema, index, total| {
            infer.complete(InferenceRequest {
                stage,
                prompt,
                input,
                schema,
                index,
                total,
            })
        },
    );
    Ok(())
}

fn add_tags(
    tags: &mut Vec<ReviewedTag>,
    key: &str,
    proposals: Vec<Tag>,
    passages: &[Passage<'_>],
    world: Option<&World>,
) {
    for tag in proposals.into_iter().take(3) {
        let Some(name) = quality::tag_name(&tag.name) else {
            continue;
        };
        let folded = catalog_key(name);
        let Some(evidence) = tag
            .evidence
            .into_iter()
            .filter_map(|quote| quote.checked(passages))
            .find(|proof| !quality::period_tag(name) || contains_name(&proof.quote, name))
        else {
            continue;
        };
        if tags.iter().any(|tag| {
            tag.record_key == key
                && catalog_key(&tag.name) == folded
                && tag.evidence.paragraph == evidence.paragraph
        }) {
            continue;
        }
        let name = world
            .and_then(|world| world.tags.iter().find(|tag| catalog_key(tag) == folded))
            .map_or(name, String::as_str);
        tags.push(ReviewedTag {
            key: format!("tag-{}", tags.len() + 1),
            record_key: key.into(),
            name: name.into(),
            evidence,
        });
    }
}

fn uncovered_middle(passages: &[Passage<'_>], timeline: &Value) -> Option<RangeInclusive<u32>> {
    let [_, [first, last], _] = scenes::coverage_ranges(passages)?;
    let width = last - first + 1;
    let margin = width / 5;
    let has_outcome = |range: RangeInclusive<u32>| {
        array(timeline, "events").ok().into_iter().flatten()
            .any(|event| scene_outcome(event, passages, &range))
    };
    if !has_outcome(first + margin..=last - margin) {
        return Some(first..=last);
    }
    if width < 6 {
        return None;
    }
    let midpoint = first + width / 2 - 1;
    // Evidence from one side of a long middle does not establish coverage of its other side.
    [(first..=midpoint, first + margin..=midpoint),
     (midpoint + 1..=last, midpoint + 1..=last - margin)]
        .into_iter()
        .find_map(|(gap, interior)| {
            let substantial = passages.iter()
                .filter(|line| line.mode == "target" && gap.contains(&line.paragraph))
                .map(|line| line.text.len()).sum::<usize>() >= MIN_PARTIAL_MIDDLE_BYTES;
            (substantial && !has_outcome(interior)).then_some(gap)
        })
}

fn uncovered_tail(part: &ScenePart<'_>, timeline: &Value) -> Option<(u32, u32)> {
    if !part.ends_scene {
        return None;
    }
    let target: Vec<_> = part
        .passages
        .iter()
        .filter(|line| line.mode == "target")
        .take_while(|line| {
            !matches!(
                catalog_key(line.text).trim_end_matches(':'),
                "примечания" | "сноски" | "footnotes"
            )
        })
        .filter(|line| !scenes::starts_scene(line.text))
        .collect();
    let last = target.last()?;
    if !part.continues_scene && target.len() < 3 {
        return None;
    }
    let tail = target[target.len() - (target.len() / 4).clamp(1, 4)].paragraph;
    let tail_range = tail..=last.paragraph;
    let covered = array(timeline, "events")
        .ok()
        .into_iter()
        .flatten()
        .any(|event| scene_outcome(event, &part.passages, &tail_range));
    (!covered).then_some((tail, last.paragraph))
}

fn event_outline(key: &str, title: &str, summary: &str) -> bool {
    !key.trim().is_empty() && fits(title, 120) && fits(summary, 1200)
}

fn scene_outcome(event: &Value, passages: &[Passage<'_>], range: &RangeInclusive<u32>) -> bool {
    let Ok(event) = serde_json::from_value::<Event>(event.clone()) else {
        return false;
    };
    event_outline(&event.key, &event.title, &event.summary)
        && !matches!(
            event.status,
            Some(ClaimStatus::Planned | ClaimStatus::Uncertain)
        )
        && event
            .evidence
            .into_iter()
            .any(|quote| range.contains(&quote.paragraph) && quote.checked(passages).is_some())
}

fn requires_review(candidate: &Value) -> bool {
    candidate["kind"] == "tag" || candidate["participation_candidate"] == true
}

fn quotes<'a>(item: &'a Value, passages: &'a [Passage<'_>]) -> impl Iterator<Item = Excerpt> + 'a {
    array(item, "evidence")
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|quote| {
            serde_json::from_value::<Quote>(quote.clone())
                .ok()?
                .checked(passages)
        })
}

fn recover_outcome(
    timeline: &mut Value,
    recovery: &Value,
    passages: &[Passage<'_>],
    gaps: &[RangeInclusive<u32>],
    keep_source_order: bool,
) {
    let Some(events) = timeline["events"].as_array_mut() else {
        return;
    };
    let mut remaining = vec![2; gaps.len()];
    for event in array(recovery, "events").ok().into_iter().flatten() {
        let Some(index) = gaps.iter().enumerate().position(|(index, gap)| {
            remaining[index] > 0 && scene_outcome(event, passages, gap)
        }) else { continue };
        let Some(key) = event["key"].as_str() else {
            continue;
        };
        let mut addition = event.clone();
        addition["key"] = json!(format!("outcome-{key}"));
        // The focused pass only receives summaries from the first pass, without its event keys.
        if let Some(time) = addition["time"].as_object_mut() {
            time.remove("relative_to");
            time.remove("order");
        }
        if keep_source_order {
            let gap = &gaps[index];
            if let Some(evidence) = addition["evidence"].as_array_mut() {
                evidence.retain(|value| {
                    serde_json::from_value::<Quote>(value.clone()).is_ok_and(|quote| {
                        gap.contains(&quote.paragraph) && quote.checked(passages).is_some()
                    })
                });
            }
            let start = quotes(&addition, passages).map(|quote| quote.paragraph).min();
            let insert_at = events.iter().position(|event| {
                quotes(event, passages).map(|quote| quote.paragraph).min()
                    .zip(start).is_some_and(|(existing, recovered)| existing > recovered)
            }).unwrap_or(events.len());
            events.insert(insert_at, addition);
        } else {
            events.push(addition);
        }
        remaining[index] -= 1;
    }
}

fn review_evidence(evidence: &[Excerpt], passages: &[Passage<'_>]) -> Vec<Value> {
    evidence
        .iter()
        .filter(|item| {
            passages.iter().any(|line| {
                line.mode == "target"
                    && line.paragraph == item.paragraph
                    && line.text.contains(&item.quote)
            })
        })
        .take(3)
        .map(|item| json!({"source_id":SOURCE_KEY,"paragraph":item.paragraph,"quote":item.quote}))
        .collect()
}

pub(super) fn decision_for<'a>(output: &'a Value, key: &str) -> Option<&'a Value> {
    let mut decisions = output
        .get("decisions")?
        .as_array()?
        .iter()
        .filter(|decision| decision["key"] == key);
    decisions.next().filter(|_| decisions.next().is_none())
}

pub(super) fn verified(
    candidate: &Value,
    decision: Option<&Value>,
    passages: &[Passage<'_>],
) -> bool {
    decision.is_some_and(|entry| {
        entry["decision"] == "accept"
            && !wrong_subject(candidate, Some(entry))
            && stated_fact_issue(candidate, passages).is_none()
            && (indexed_review_quote(entry, candidate, passages)
                || quotes(entry, passages).any(|proof| {
                    quotes(candidate, passages)
                        .any(|original| original.paragraph == proof.paragraph)
                }))
    })
}

fn indexed_review_quote(decision: &Value, candidate: &Value, passages: &[Passage<'_>]) -> bool {
    let Some(index) = decision["evidence_index"]
        .as_u64()
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| index.checked_sub(1))
    else {
        return false;
    };
    candidate["evidence"]
        .as_array()
        .and_then(|quotes| quotes.get(index))
        .and_then(|quote| serde_json::from_value::<Quote>(quote.clone()).ok())
        .and_then(|quote| quote.checked(passages))
        .is_some()
}

fn stated_fact_issue(item: &Value, passages: &[Passage<'_>]) -> Option<&'static str> {
    if item["kind"] != "fact" || item["status"] != "stated" {
        return None;
    }
    let value_is_tentative = item["value"].as_str().is_some_and(tentative);
    for excerpt in quotes(item, passages) {
        if tentative(&excerpt.quote) {
            return Some("Проверьте степень достоверности. В цитате есть вопрос или предположение");
        }
        if !value_is_tentative
            && passages.iter().any(|line| {
                line.mode == "target"
                    && line.paragraph == excerpt.paragraph
                    && tentative_context(line.text, &excerpt.quote)
            })
        {
            return Some(
                "Проверьте степень достоверности. Цитата взята из вопроса или предположения",
            );
        }
    }
    if item["subject"]
        .as_str()
        .zip(item["attributed_to"].as_str())
        .is_some_and(|(subject, speaker)| {
            !contains_name(subject, speaker) && !contains_name(speaker, subject)
        })
    {
        return Some("Проверьте атрибуцию. Утверждение опирается на слова другого говорящего");
    }
    None
}

pub(super) fn tentative(text: &str) -> bool {
    text.contains('?')
        || catalog_key(text)
            .split(|c: char| !c.is_alphabetic())
            .any(|word| {
                matches!(
                    word,
                    "наверное"
                        | "вероятно"
                        | "возможно"
                        | "предположил"
                        | "предположила"
                        | "подозревал"
                        | "подозревала"
                        | "probably"
                        | "perhaps"
                        | "maybe"
                        | "suspected"
                )
            })
}

fn reported_qualification(text: &str) -> bool {
    let text = catalog_key(text);
    [
        "мне показалось", "мне кажется", "я предположил", "я предположила",
        "it seemed to me", "it seems to me", "my impression was", "i guessed",
    ]
    .into_iter()
    .any(|phrase| text.contains(phrase))
}

fn tentative_context(text: &str, quote: &str) -> bool {
    const BOUNDARY: [char; 6] = ['.', '!', '?', '…', ';', '\n'];
    text.match_indices(quote).any(|(start, _)| {
        let before = text[..start].rsplit(BOUNDARY).next().unwrap_or_default();
        let after = &text[start + quote.len()..];
        let trailing = after.split_inclusive(BOUNDARY).next().unwrap_or_default();
        tentative(before) || (!quote.ends_with(BOUNDARY) && tentative(trailing))
    })
}

fn apply_review(
    messages: &mut HashMap<String, String>,
    batch: &[Value],
    output: &Value,
    passages: &[Passage<'_>],
) {
    for item in batch {
        let Some(key) = item["key"].as_str() else {
            continue;
        };
        let decision = decision_for(output, key);
        let status = match decision.and_then(|entry| entry["decision"].as_str()) {
            Some("accept") if verified(item, decision, passages) => "Модель подтвердила",
            Some("accept") if wrong_subject(item, decision) => {
                "Модель указала, что сведение относится к другой карточке"
            }
            Some("accept") => stated_fact_issue(item, passages)
                .unwrap_or("В решении модели нет проверяемой цитаты. Нужна проверка автором"),
            Some("reject") => "Модель предлагает отклонить",
            Some("merge_candidate") => "Модель предлагает проверить совпадение",
            Some("needs_review") => "Модель просит проверить",
            _ => "Нет решения модели. Нужна проверка автором",
        };
        let reason = decision
            .and_then(|entry| entry["reason"].as_str())
            .filter(|text| fits(text, 320))
            .unwrap_or_default();
        let correction = decision
            .and_then(|entry| entry["correction"].as_str())
            .filter(|text| fits(text, 320));
        let mut message = format!("{status}. {reason}");
        if let Some(correction) = correction {
            message.push_str(&format!("\nПредлагаемая правка — {correction}"));
        }
        messages
            .entry(key.to_owned())
            .and_modify(|previous| {
                if !previous.contains(&message) {
                    previous.push('\n');
                    previous.push_str(&message);
                }
            })
            .or_insert(message);
    }
}

fn array<'a>(value: &'a Value, field: &str) -> Result<&'a [Value], String> {
    value
        .get(field)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| format!("Модель вернула ответ без списка «{field}»."))
}

fn fits(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.chars().count() <= limit
}

fn register_reference(draft: &mut AnalysisDraft, entry: &ProjectCard<'_>, proof: &Excerpt) {
    if let std::collections::hash_map::Entry::Vacant(position) =
        draft.reference_positions.entry(entry.key.clone())
    {
        position.insert(draft.packet.references.len());
        draft
            .packet
            .references
            .push(project_reference(entry, &entry.key, proof));
    }
}

fn same_claim(old: &Claim, claim: &Claim) -> bool {
    catalog_key(&old.field) == catalog_key(&claim.field)
        && catalog_key(&old.value) == catalog_key(&claim.value)
        && old.status == claim.status
        && old.attributed_to.as_deref().map(catalog_key)
            == claim.attributed_to.as_deref().map(catalog_key)
        && old.time.as_deref().map(catalog_key) == claim.time.as_deref().map(catalog_key)
}

fn already_known_claim(
    draft: &AnalysisDraft,
    indices: &[usize],
    cards: &[&ProjectCard<'_>],
    key: &str,
    claim: &Claim,
) -> bool {
    indices.iter().any(|&index| {
        let fact = &draft.packet.facts[index];
        !draft.rejected.contains(&fact.key) && same_claim(&fact.claim, claim)
    }) || cards
        .iter()
        .find(|card| card.key == key)
        .is_some_and(|card| {
            card.record
                .facts
                .iter()
                .any(|fact| same_claim(&fact.claim, claim))
        })
}

fn project_reference(entry: &ProjectCard<'_>, key: &str, proof: &Excerpt) -> ReviewedReference {
    ReviewedReference {
        key: key.to_owned(),
        record_id: entry.record.id.clone(),
        kind: entry.record.kind,
        title: entry.record.title.clone(),
        evidence: proof.clone(),
    }
}

fn contains_name(text: &str, name: &str) -> bool {
    let text = catalog_key(text);
    let name = catalog_key(name);
    text.match_indices(&name).any(|(start, _)| {
        let end = start + name.len();
        !text[..start]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
            && !text[end..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric)
    })
}

fn has_number(text: &str, expected: i64) -> bool {
    text.split(|character: char| !character.is_ascii_digit() && character != '-')
        .any(|token| token.parse::<i64>() == Ok(expected))
        || super::temporal::spelled_number(text).is_some_and(|year| year == expected)
}

fn entry(kind: Kind, title: &str, summary: String, evidence: Vec<Excerpt>) -> ReviewedRecord {
    ReviewedRecord {
        key: String::new(),
        kind,
        title: title.to_owned(),
        summary,
        subcategory: "Из анализа".into(),
        aliases: Vec::new(),
        tags: Vec::new(),
        properties: BTreeMap::new(),
        time_label: String::new(),
        year: None,
        chapter: None,
        relative: None,
        evidence,
    }
}

fn conflicting_project_alias(
    kind: Kind,
    alias: &str,
    claims: &[Claim],
    world: Option<&World>,
) -> bool {
    let alias = super::maintenance::name_key(alias);
    world.is_some_and(|world| {
        world
            .records
            .iter()
            .filter(|record| {
                !record.archived
                    && record.kind == kind
                    && super::maintenance::name_key(&record.title) == alias
            })
            .any(|record| {
                conflicting_claims(claims.iter(), record.facts.iter().map(|fact| &fact.claim))
            })
    })
}

fn conflicting_claims<'a>(
    left: impl IntoIterator<Item = &'a Claim>,
    right: impl IntoIterator<Item = &'a Claim>,
) -> bool {
    let right: Vec<_> = right.into_iter().collect();
    left.into_iter().any(|left| {
        right
            .iter()
            .any(|right| super::maintenance::invariant_claim_conflict(left, right))
    })
}

pub fn discard_conflicting_aliases(draft: &mut AnalysisDraft, world: Option<&World>) {
    let mut by_name = HashMap::<(String, String), Vec<usize>>::new();
    for (index, record) in draft.packet.records.iter().enumerate() {
        by_name
            .entry((
                record.kind.as_str().into(),
                super::maintenance::name_key(&record.title),
            ))
            .or_default()
            .push(index);
    }
    let mut facts = HashMap::<&str, Vec<&Claim>>::new();
    for fact in &draft.packet.facts {
        facts
            .entry(fact.record_key.as_str())
            .or_default()
            .push(&fact.claim);
    }
    let mut conflicts = Vec::new();
    for (index, record) in draft.packet.records.iter().enumerate() {
        let own = facts
            .get(record.key.as_str())
            .map_or(&[][..], Vec::as_slice);
        for alias in &record.aliases {
            let name = (
                record.kind.as_str().into(),
                super::maintenance::name_key(alias),
            );
            let draft_conflict = by_name.get(&name).is_some_and(|matches| {
                matches.iter().any(|other| {
                    *other != index
                        && conflicting_claims(
                            own.iter().copied(),
                            facts
                                .get(draft.packet.records[*other].key.as_str())
                                .map_or(&[][..], Vec::as_slice)
                                .iter()
                                .copied(),
                        )
                })
            });
            let project_conflict = world.and_then(|world| {
                world
                    .records
                    .iter()
                    .filter(|candidate| {
                        !candidate.archived
                            && candidate.kind == record.kind
                            && super::maintenance::name_key(&candidate.title) == name.1
                    })
                    .find(|candidate| {
                        conflicting_claims(
                            own.iter().copied(),
                            candidate.facts.iter().map(|fact| &fact.claim),
                        )
                    })
            });
            if draft_conflict || project_conflict.is_some() {
                conflicts.push((
                    record.key.clone(),
                    alias.clone(),
                    project_conflict.map(|candidate| candidate.id.clone()),
                ));
            }
        }
    }
    for (key, alias, project_id) in conflicts {
        if let Some(record) = draft
            .packet
            .records
            .iter_mut()
            .find(|record| record.key == key)
        {
            record.aliases.retain(|name| {
                super::maintenance::name_key(name) != super::maintenance::name_key(&alias)
            });
        }
        if let Some(project_id) = project_id {
            if let Some(choices) = draft.identity_choices.get_mut(&key) {
                choices.retain(|choice| choice.record_id != project_id);
            }
        }
        if let Some(record) = draft.packet.records.iter().find(|record| record.key == key) {
            draft.notes.push(format!(
                "Псевдоним «{alias}» карточки «{}» исключён: подтверждённые свойства сущностей конфликтуют.",
                record.title
            ));
        }
    }
}

fn remember(
    mut entry: ReviewedRecord,
    separate: bool,
    draft: &mut AnalysisDraft,
    names: &mut HashMap<(String, String, Option<u32>), usize>,
) -> String {
    let identity = (
        entry.kind.as_str().to_owned(),
        catalog_key(&entry.title),
        separate.then(|| entry.evidence[0].paragraph),
    );
    if let Some(index) = names.get(&identity) {
        let existing = &mut draft.packet.records[*index];
        for excerpt in entry.evidence {
            if !existing.evidence.contains(&excerpt) {
                existing.evidence.push(excerpt);
            }
        }
        for alias in entry.aliases {
            if !existing
                .aliases
                .iter()
                .any(|name| catalog_key(name) == catalog_key(&alias))
            {
                existing.aliases.push(alias);
            }
        }
        for (field, value) in entry.properties {
            if let Some(previous) = existing.properties.get(&field) {
                if previous != &value {
                    draft.notes.push(format!(
                        "«{}» — разные значения поля «{field}»: {previous} / {value}",
                        existing.title
                    ));
                }
            } else {
                existing.properties.insert(field, value);
            }
        }
        return existing.key.clone();
    }
    let index = draft.packet.records.len();
    entry.key = format!("card-{}", index + 1);
    let key = entry.key.clone();
    names.insert(identity, index);
    draft.packet.records.push(entry);
    key
}

fn cycle<'a>(records: &'a [ReviewedRecord], key: &str, mut anchor: &'a str) -> bool {
    for _ in 0..records.len() {
        if anchor == key {
            return true;
        }
        let Some(next) = proposal_index(anchor, "card-")
            .and_then(|index| records.get(index))
            .and_then(|entry| entry.relative.as_ref())
        else {
            return false;
        };
        anchor = &next.key;
    }
    true
}

fn push_notes(notes: &mut Vec<String>, output: &Value, passages: &[Passage<'_>]) {
    if let Ok(entries) = array(output, "review_notes") {
        for item in entries {
            if let Some(note) = item["note"].as_str().filter(|text| fits(text, 400)) {
                let supported = array(item, "evidence")
                    .ok()
                    .into_iter()
                    .flatten()
                    .any(|raw| {
                        serde_json::from_value::<Quote>(raw.clone())
                            .ok()
                            .and_then(|quote| quote.checked(passages))
                            .is_some()
                    });
                if supported && !notes.iter().any(|text| text == note) {
                    notes.push(note.to_owned());
                }
            }
        }
    }
}

fn object(fields: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":fields,"required":required,"additionalProperties":false})
}

fn list(items: Value, limit: usize) -> Value {
    json!({"type":"array","items":items,"maxItems":limit})
}

fn schema(stage: PromptStage, quick: bool) -> Value {
    let string = json!({"type":"string"});
    let nullable = json!({"type":["string","null"]});
    let integer = json!({"type":["integer","null"]});
    let status = json!({"enum":["stated","attributed","uncertain","planned","in_game"]});
    let evidence = list(
        object(
            json!({"source_id":{"const":SOURCE_KEY},"paragraph":{"type":"integer"},"quote":string}),
            &["source_id", "paragraph", "quote"],
        ),
        2,
    );
    let notes = list(
        object(
            json!({"kind":string,"note":string,"evidence":evidence}),
            &["note", "evidence"],
        ),
        5,
    );
    let tags = list(
        object(
            json!({"name":string,"evidence":evidence}),
            &["name", "evidence"],
        ),
        3,
    );
    match stage {
        PromptStage::Catalog => {
            let fact = object(
                json!({"field":string,"value":string,"status":status,
                "attributed_to":nullable,"time":nullable,"evidence":evidence}),
                &["field", "value", "status", "evidence"],
            );
            let card = object(
                json!({"key":string,"existing_id":nullable,"kind":{"enum":["character","organization","country","place","lore"]},
                "title":string,"aliases":list(string, 4),"facts":list(fact, 4),
                "descriptive":{"type":"boolean"},"tags":tags}),
                &["kind", "title", "aliases", "facts"],
            );
            object(
                json!({"cards":list(card, 8),"review_notes":notes}),
                &["cards", "review_notes"],
            )
        }
        PromptStage::Chronology => {
            let time = object(
                json!({"calendar_year":integer,"chapter":integer,"label":nullable,"relative_to":nullable,
                "order":{"enum":["before","after",null]}}),
                &["order"],
            );
            let required: &[&str] = if quick {
                &["key", "title", "summary", "evidence"]
            } else {
                &["key", "title", "summary", "time", "evidence"]
            };
            let event = object(
                json!({"key":string,"existing_id":nullable,"clarification":nullable,"title":string,"summary":string,"participants":list(string.clone(), 8),
                "time":time,"status":status,"attributed_to":nullable,"evidence":evidence,"tags":tags}),
                required,
            );
            let edge = object(
                json!({"from":string,"to":string,"label":string,"directed":{"type":"boolean"},
                "start":nullable,"end":nullable,"end_status":{"enum":["bounded","ongoing","unknown"]},
                "observed_at":nullable,"evidence":evidence}),
                &["from", "to", "label", "directed", "end_status", "evidence"],
            );
            object(
                json!({"events":list(event, 6),"relations":list(edge, 8),"review_notes":notes}),
                &["events", "relations", "review_notes"],
            )
        }
        PromptStage::Review => {
            let revision = object(
                json!({"label":string,"reverse":{"type":"boolean"},"directed":{"type":"boolean"}}),
                &["label", "reverse", "directed"],
            );
            let decision = object(
                json!({"key":string,"decision":{"enum":["accept","merge_candidate","needs_review","reject"]},
                "reason":string,"merge_into":nullable,"correction":nullable,"evidence":evidence,
                "wrong_subject":{"type":"boolean"},
                "evidence_index":{"type":"integer","minimum":1,"maximum":3},
                "relation_revision":revision,
                "fact_revision":object(
                    json!({"subject_key":string,"value":string,"status":status,"attributed_to":nullable,"time":nullable}),
                    &["value","status"],
                )}),
                &["key", "decision"],
            );
            let issue = object(
                json!({"question":string,"candidate_keys":list(string, 8)}),
                &["question", "candidate_keys"],
            );
            object(
                json!({"decisions":list(decision, 22),"unresolved":list(issue, 4)}),
                &["decisions", "unresolved"],
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Project, Record, Relation, Timing};

    #[test]
    fn chronology_schema_requires_an_explicit_order_field() {
        let chronology_schema = schema(PromptStage::Chronology, false);
        let required = chronology_schema["properties"]["events"]["items"]["properties"]["time"]
            ["required"]
            .as_array()
            .unwrap();
        assert!(required.contains(&json!("order")), "{required:?}");
    }

    #[test]
    fn default_analysis_options_keep_the_checkpoint_payload_stable() {
        assert_eq!(
            serde_json::to_value(AnalysisOptions::default()).unwrap(),
            json!({"preset":"balanced","fragment_kib":null})
        );
        let legacy: AnalysisOptions = serde_json::from_value(
            json!({"preset":"balanced","fragment_kib":null}),
        ).unwrap();
        assert_eq!(legacy.fragmentation, FragmentationMode::Fixed);
        let enabled = AnalysisOptions {
            fragment_limit_kib: Some(24),
            fragmentation: FragmentationMode::SemanticDynamicProgramming,
            review_batch: Some(16),
            review_mixed: true,
            relation_pass: true,
            parallel_slots: Some(4),
            ..AnalysisOptions::default()
        };
        let value = serde_json::to_value(enabled).unwrap();
        assert_eq!(value["fragment_limit_kib"], 24);
        assert_eq!(value["fragmentation"], "semantic_dynamic_programming");
        assert_eq!(value["review_batch"], 16);
        assert_eq!(value["review_mixed"], true);
        assert_eq!(value["relation_pass"], true);
        assert_eq!(value["parallel_slots"], 4);
    }

    #[test]
    fn accepts_a_spelled_year_but_does_not_invent_the_next_calendar_year() {
        let arrival = "В тысяча девятьсот девяносто девятом году Мира приехала в город.";
        let letter = "На следующий год Мира получила письмо.";
        let draft = analyze_with_options(
            &format!("{arrival}\n{letter}"),
            &PromptOverrides::default(),
            None,
            None,
            AnalysisLanguage::Russian,
            AnalysisOptions {
                preset: AnalysisPreset::Quick,
                ..AnalysisOptions::default()
            },
            |stage, _, _, _, _, _| {
                Ok(match stage {
                    PromptStage::Catalog => json!({"cards":[]}),
                    PromptStage::Chronology => json!({"events":[
                        {"key":"arrival","title":"Приезд","summary":"Мира приехала в город.",
                            "time":{"calendar_year":1999,"label":"тысяча девятьсот девяносто девятый год","order":null},
                            "evidence":[{"source_id":"source","paragraph":1,"quote":arrival}]},
                        {"key":"letter","title":"Письмо","summary":"Мира получила письмо.",
                            "time":{"label":"2000 год","order":null},
                            "evidence":[{"source_id":"source","paragraph":2,"quote":letter}]}
                    ],"relations":[]}),
                    PromptStage::Review => panic!("quick analysis made a review request"),
                })
            },
        )
        .unwrap();
        let arrival = draft
            .packet
            .records
            .iter()
            .find(|record| record.title == "Приезд")
            .unwrap();
        assert_eq!(arrival.year, Some(1999));
        assert!(!arrival.properties.contains_key(UNVERIFIED_YEAR));
        let letter = draft
            .packet
            .records
            .iter()
            .find(|record| record.title == "Письмо")
            .unwrap();
        assert_eq!(letter.year, None);
        assert_eq!(
            letter.properties.get(UNVERIFIED_YEAR).map(String::as_str),
            Some("2000")
        );
    }

    #[test]
    fn conflicting_aliases_are_removed_without_losing_entities_or_facts() {
        let body = "Sugar drink contains sugar. Herbal drink contains herbs.";
        let proof = json!({"source_id":"source","paragraph":1,"quote":body});
        let draft = analyze(
            body,
            &PromptOverrides::default(),
            8192,
            None,
            |stage, _, _, _, _, _| {
                Ok(match stage {
                    PromptStage::Catalog => json!({"cards":[
                    {"kind":"lore","title":"Sugar drink","aliases":["Herbal drink"],"facts":[
                        {"field":"composition","value":"sugar","status":"stated","evidence":[proof]}
                    ]},
                    {"kind":"lore","title":"Herbal drink","aliases":[],"facts":[
                        {"field":"composition","value":"herbs","status":"stated","evidence":[proof]}
                    ]}
                ],"review_notes":[]}),
                    PromptStage::Chronology => {
                        json!({"events":[],"relations":[],"review_notes":[]})
                    }
                    PromptStage::Review => json!({"decisions":[],"unresolved":[]}),
                })
            },
        )
        .unwrap();
        assert_eq!(draft.packet.records.len(), 2);
        assert_eq!(draft.packet.facts.len(), 2);
        assert!(draft.packet.records[0].aliases.is_empty());
        assert!(draft.packet.records[1].aliases.is_empty());
        assert!(draft.notes.iter().any(|note| note.contains("конфликт")));
    }

    #[test]
    fn keeps_shared_review_text_before_the_varying_candidates() {
        let payload =
            json!({"paragraphs":[{"text":"An archived letter."}], "candidates":[{"key":"fact-1"}]});
        let mut next = payload.clone();
        next["candidates"][0]["key"] = json!("fact-2");
        let first = request_json(&payload).unwrap();
        let second = request_json(&next).unwrap();
        let prefix = first.split_once("\"candidates\":").unwrap().0;
        assert!(prefix.contains("An archived letter."));
        assert!(second.starts_with(prefix));
        assert_eq!(serde_json::from_str::<Value>(&first).unwrap(), payload);
        assert_eq!(serde_json::from_str::<Value>(&second).unwrap(), next);
    }

    #[test]
    fn quick_preserves_a_report_qualification_from_verified_event_evidence() {
        let qualification = "It seemed to me that the gate was locked.";
        let body = format!("The keeper turned the lamp off.\n{qualification}");
        let draft = analyze_with_options(
            &body,
            &PromptOverrides::default(),
            None,
            None,
            AnalysisLanguage::English,
            AnalysisOptions { preset: AnalysisPreset::Quick, ..AnalysisOptions::default() },
            |stage, _, _, _, _, _| match stage {
                PromptStage::Catalog => Ok(json!({"cards":[]})),
                PromptStage::Chronology => Ok(json!({"events":[{
                    "key":"gate", "title":"The keeper reports that the gate is locked",
                    "summary":"The keeper turns off the lamp and says that the gate is locked.",
                    "evidence":[
                        {"source_id":"source","paragraph":1,"quote":"The keeper turned the lamp off."},
                        {"source_id":"source","paragraph":2,"quote":qualification}
                    ]
                }],"relations":[]})),
                PromptStage::Review => panic!("quick analysis made a review request"),
            },
        ).unwrap();
        let event = &draft.packet.records[0];
        assert_eq!(event.properties["Оговорка в источнике"], qualification);
        assert!(!event.properties.contains_key("Статус сведений"));
    }

    #[test]
    fn warns_about_tentative_citations_without_a_review_request_in_quick() {
        let body = "Perrin suspected that Iona Reed sold the map. Iona Reed works at the archive.";
        let draft = analyze_with_options(
            body, &PromptOverrides::default(), None, None, AnalysisLanguage::English,
            AnalysisOptions { preset: AnalysisPreset::Quick, fragment_kib: None, ..AnalysisOptions::default() },
            |stage, _, _, _, _, _| match stage {
                PromptStage::Catalog => Ok(json!({"cards":[{
                    "kind":"character","title":"Iona Reed","aliases":[],
                    "facts":[
                        {"field":"Action","value":"Sold the map","status":"stated","evidence":[
                            {"source_id":"source","paragraph":1,"quote":"Iona Reed sold the map"}
                        ]},
                        {"field":"Occupation","value":"Works at the archive","status":"stated","evidence":[
                            {"source_id":"source","paragraph":1,"quote":"Iona Reed works at the archive"}
                        ]}
                    ]
                }]})),
                PromptStage::Chronology => Ok(json!({"events":[],"relations":[]})),
                PromptStage::Review => panic!("quick analysis made a review request"),
            },
        ).unwrap();
        assert!(draft.review["fact-1"].contains("предположен"));
        assert!(!draft.rejected.contains("fact-1"));
        assert!(!draft.review.contains_key("fact-2"));
    }

    #[test]
    fn quick_prefetch_keeps_chronology_in_source_order() {
        use PromptStage::{Catalog, Chronology, Review};

        #[derive(Default)]
        struct TestInference {
            pairs: Vec<[(PromptStage, usize); 2]>,
            groups: Vec<Vec<(PromptStage, usize)>>,
            parallel: bool,
            slots: usize,
        }

        impl AnalysisInference for TestInference {
            fn parallel_requests(&self) -> bool {
                self.parallel
            }

            fn parallel_slots(&self) -> usize {
                if self.parallel {
                    self.slots.max(2)
                } else {
                    1
                }
            }

            fn complete_group(
                &mut self,
                requests: Vec<InferenceRequest<'_>>,
            ) -> Vec<Result<Value, String>> {
                if requests.len() == 2 {
                    let requests: [InferenceRequest<'_>; 2] = match requests.try_into() {
                        Ok(requests) => requests,
                        Err(_) => unreachable!(),
                    };
                    return self.complete_pair(requests).into_iter().collect();
                }
                self.groups.push(
                    requests
                        .iter()
                        .map(|request| (request.stage, request.index))
                        .collect(),
                );
                requests
                    .into_iter()
                    .map(|request| self.complete(request))
                    .collect()
            }

            fn complete_pair(
                &mut self,
                requests: [InferenceRequest<'_>; 2],
            ) -> [Result<Value, String>; 2] {
                self.pairs.push(requests.map(|r| (r.stage, r.index)));
                let [chronology, catalog] = requests;
                let catalog = self.complete(catalog);
                [self.complete(chronology), catalog]
            }

            fn complete(&mut self, request: InferenceRequest<'_>) -> Result<Value, String> {
                let index = request.index;
                let paragraph = index * 2;
                let text = format!("The archivist locked gate {index}.");
                let proof = json!({"source_id":"source","paragraph":paragraph,"quote":text});
                Ok(match request.stage {
                    Catalog => {
                        assert!(request.input.get("cards").is_none());
                        json!({"cards":[{"kind":"place","title":format!("Gate {index}"),"aliases":[],"facts":[
                            {"field":"Condition","value":"Locked","status":"stated","evidence":[proof]}
                        ]}]})
                    }
                    Chronology => {
                        let cards = request.input["cards"].as_array().unwrap();
                        assert!(cards
                            .iter()
                            .any(|card| card["title"] == format!("Gate {index}")));
                        if index > 1 {
                            assert!(cards
                                .iter()
                                .any(|card| card["title"] == format!("Locking {}", index - 1)));
                        }
                        json!({"events":[{"key":"locked","title":format!("Locking {index}"),"summary":text,"time":{},
                            "evidence":[proof]}],"relations":[]})
                    }
                    Review => panic!("quick analysis omits review"),
                })
            }
        }

        let body = "Chapter 1\nThe archivist locked gate 1.\nChapter 2\nThe archivist locked gate 2.\nChapter 3\nThe archivist locked gate 3.";
        let run = |infer: &mut TestInference| {
            analyze_scoped_with_inference(
                body,
                &PromptOverrides::default(),
                None,
                None,
                AnalysisLanguage::English,
                AnalysisOptions {
                    preset: AnalysisPreset::Quick,
                    fragment_kib: None,
                    ..AnalysisOptions::default()
                },
                &AnalysisScope::default(),
                infer,
            )
            .unwrap()
        };
        let serial = run(&mut TestInference::default());
        let mut overlapped = TestInference {
            parallel: true,
            ..Default::default()
        };
        let draft = run(&mut overlapped);
        assert_eq!(
            overlapped.pairs,
            [
                [(Chronology, 1), (Catalog, 2)],
                [(Chronology, 2), (Catalog, 3)]
            ]
        );
        assert_eq!(json!(draft.packet), json!(serial.packet));
        let mut grouped = TestInference {
            parallel: true,
            slots: 4,
            ..Default::default()
        };
        let grouped_draft = run(&mut grouped);
        assert_eq!(
            grouped.groups,
            [
                vec![(Chronology, 1), (Catalog, 2), (Catalog, 3)],
                vec![(Chronology, 2)],
                vec![(Chronology, 3)],
            ]
        );
        assert!(grouped.pairs.is_empty());
        assert_eq!(json!(grouped_draft.packet), json!(serial.packet));
    }

    #[test]
    fn keeps_a_returning_character_available_after_twenty_other_events() {
        let body = (1..=24)
            .map(|chapter| {
                let subject = if matches!(chapter, 1 | 24) {
                    "Iona Reed"
                } else {
                    "The clerk"
                };
                format!("Chapter {chapter}\n{subject} sealed the report.")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let draft = analyze_with_options(
            &body, &PromptOverrides::default(), None, None, AnalysisLanguage::English,
            AnalysisOptions { preset: AnalysisPreset::Quick, fragment_kib: None, ..AnalysisOptions::default() },
            |stage, _, input, _, index, _| {
                let iona = matches!(index, 1 | 24);
                let proof = json!({"source_id":"source","paragraph":index * 2,
                    "quote":if iona {"Iona Reed sealed the report."} else {"The clerk sealed the report."}});
                Ok(match stage {
                    PromptStage::Catalog if iona => json!({"cards":[{
                        "kind":"character","title":"Iona Reed","aliases":[],
                        "facts":[{"field":"Action","value":"Sealed the report","status":"stated","evidence":[proof]}]
                    }]}),
                    PromptStage::Catalog => json!({"cards":[]}),
                    PromptStage::Chronology => {
                        if index == 24 {
                            let cards = input["cards"].as_array().unwrap();
                            assert_eq!(cards.len(), 20);
                            assert_eq!(cards[0]["key"], "card-1");
                            assert_eq!(cards[0]["title"], "Iona Reed");
                        }
                        json!({"events":[{
                            "key":"report", "title":"Sealed report", "summary":"The report was sealed.",
                            "time":{}, "evidence":[proof]
                        }],"relations":[]})
                    }
                    PromptStage::Review => panic!("quick analysis made a review request"),
                })
            },
        ).unwrap();
        assert_eq!(draft.packet.records.len(), 25);
        assert_eq!(draft.packet.facts.len(), 2);
    }

    #[test]
    fn imports_a_large_book_and_analyzes_the_final_chapter_at_its_original_position() {
        use std::fmt::Write;

        let mut book = String::new();
        let filler = "The register held the inventory of the vault. ".repeat(24);
        for chapter in 1..300 {
            writeln!(book, "Chapter {chapter}").unwrap();
            for _ in 0..32 {
                writeln!(book, "{filler}").unwrap();
            }
        }
        let line = "Iona Reed locked the vault.";
        write!(book, "Chapter 300\n{line}").unwrap();
        assert!(book.len() > 8 * 1024 * 1024);
        let folder = tempfile::tempdir().unwrap();
        let archive = crate::storage::Archive::new(folder.path().to_owned()).unwrap();
        let project = archive
            .create("Long book".into(), String::new(), false)
            .unwrap();
        let source = archive
            .import_source(&project.id, "Three hundred chapters".into(), book)
            .unwrap();
        let source = archive.source(&project.id, &source.id).unwrap();
        let chapter =
            super::super::chapters::select(&super::super::chapters::find(&source.body), "300")
                .unwrap();
        let final_paragraph = 299 * 33 + 2;
        assert_eq!(chapter, [final_paragraph - 1..=final_paragraph]);
        let draft = analyze_scoped(
            &source.body,
            &PromptOverrides::default(),
            None,
            None,
            AnalysisLanguage::English,
            AnalysisOptions {
                preset: AnalysisPreset::Quick,
                fragment_kib: None,
                ..AnalysisOptions::default()
            },
            &AnalysisScope {
                paragraphs: chapter,
                previous_source: None,
            },
            |stage, _, input, _, index, total| {
                assert_eq!((index, total), (1, 1));
                assert_eq!(input["paragraphs"].as_array().unwrap().len(), 2);
                Ok(match stage {
                    PromptStage::Catalog => json!({"cards":[]}),
                    PromptStage::Chronology => json!({"events":[{
                        "key":"locked", "title":"The vault was locked", "summary":line, "time":{},
                        "evidence":[{"source_id":"source","paragraph":final_paragraph,"quote":line}]
                    }],"relations":[]}),
                    PromptStage::Review => panic!("quick analysis made a review request"),
                })
            },
        )
        .unwrap();
        assert_eq!(draft.packet.records[0].chapter, Some(300));
        assert_eq!(
            draft.packet.records[0].evidence[0].paragraph,
            final_paragraph
        );
    }

    #[test]
    fn revisits_the_selected_chapter_and_appends_corrections_to_the_same_source() {
        let temp = tempfile::tempdir().unwrap();
        let archive = crate::storage::Archive::new(temp.path().to_owned()).unwrap();
        let project = archive
            .create("Liren".into(), String::new(), false)
            .unwrap();
        let body = "Глава первая. Ворота\nМира ждала у ворот.\n\nГлава вторая. Весть\nМира Вейл сообщила, что гонец, возможно, исчез.\nОна узнала о гонце от Тарена.";
        let proof =
            json!({"paragraph":4,"quote":"Мира Вейл сообщила, что гонец, возможно, исчез."});
        let old: ReviewedAnalysis = serde_json::from_value(json!({
            "records":[
                {"key":"mira","kind":"character","title":"Мира Вейл","summary":"","subcategory":"Герои","evidence":[proof]},
                {"key":"event","kind":"event","title":"Весть о гонце","summary":"Гонец исчез.","subcategory":"Вести","evidence":[proof]}
            ],
            "facts":[{"key":"old","record_key":"mira","claim":{
                "field":"Весть","value":"Гонец исчез","status":"stated","evidence":[proof]
            }}],
            "relations":[]
        })).unwrap();
        let source = archive
            .apply_reviewed_analysis(&project.id, "Том".into(), body.into(), old)
            .unwrap();
        let world = archive.world(&project.id).unwrap();
        let mut reviewed = false;
        let draft = analyze_scoped(
            body, &PromptOverrides::default(), None, Some(&world), AnalysisLanguage::Russian,
            AnalysisOptions { preset: AnalysisPreset::Quick, ..AnalysisOptions::default() },
            &AnalysisScope { paragraphs: vec![3..=5], previous_source: Some(source.source_id.clone()) },
            |stage, prompt, data, _, _, _| {
                assert!(prompt.contains(if stage == PromptStage::Review { "proposed refinements" } else { "second pass" }));
                assert!(data["paragraphs"].as_array().unwrap().iter().all(|line| line["paragraph"].as_u64().unwrap() >= 3));
                let context = data["project_cards"].as_array().unwrap().iter().find(|row| row["title"] == "Мира Вейл").unwrap();
                assert_eq!(context["properties"][0]["status"], "stated");
                let proof = json!({"source_id":"source","paragraph":4,"quote":proof["quote"]});
                match stage {
                    PromptStage::Catalog => Ok(json!({"cards":[{
                        "key":"mira","existing_id":context["id"],"kind":"character","title":"Мира Вейл","aliases":[],
                        "facts":[
                            {"field":"Весть","value":"Гонец исчез","status":"stated","evidence":[proof]},
                            {"field":"Весть","value":"Гонец исчез","status":"attributed","attributed_to":"Мира Вейл","evidence":[proof]}
                        ]
                    }]})),
                    PromptStage::Chronology => Ok(json!({"events":[{
                        "key":"news","title":"Весть о гонце","summary":"Прозвучала версия об исчезновении гонца.",
                        "clarification":"Исчезновение гонца было версией.","status":"uncertain","time":{},"evidence":[proof]
                    }],"relations":[]})),
                    PromptStage::Review => {
                        reviewed = true;
                        assert_eq!(data["candidates"][0]["status"], "attributed");
                        Ok(json!({"decisions":[
                            {"key":"fact-1","decision":"accept","evidence":[proof]},
                            {"key":"fact-2","decision":"accept","evidence":[proof]}
                        ]}))
                    }
                }
            },
        ).unwrap();
        assert!(reviewed);
        assert!(draft.packet.records.is_empty());
        assert_eq!(draft.packet.facts.len(), 2);
        let selected = draft
            .selected(&HashSet::from(["fact-1".into(), "fact-2".into()]))
            .unwrap();
        let applied = archive
            .append_reviewed_analysis_to_source(
                &project.id,
                &source.source_id,
                body.into(),
                selected,
            )
            .unwrap();
        assert_eq!(applied.source_id, source.source_id);
        let updated = archive.world(&project.id).unwrap();
        assert_eq!(updated.sources.len(), 1);
        assert_eq!(updated.records.len(), 2);
        assert_eq!(
            updated
                .records
                .iter()
                .map(|record| record.facts.len())
                .sum::<usize>(),
            3
        );
        assert!(updated
            .records
            .iter()
            .flat_map(|record| &record.facts)
            .all(|fact| fact.claim.evidence[0].paragraph == 4));
    }

    #[test]
    fn restores_relative_order_from_explicit_label_when_order_is_missing() {
        let body = "Мира появилась через час после падения башни.";
        let draft = analyze(body, &PromptOverrides::default(), 8192, None, |stage, _, _, _, _, _| {
            Ok(match stage {
                PromptStage::Catalog => json!({"cards":[],"review_notes":[]}),
                PromptStage::Chronology => json!({
                    "events":[
                        {"key":"fall","title":"Падение башни","summary":"Башня упала","time":{},"evidence":[{"source_id":"source","paragraph":1,"quote":body}]},
                        {"key":"return","title":"Возвращение Миры","summary":"Мира появилась через час после падения башни","time":{"label":"через час после падения башни","relative_to":"fall"},"evidence":[{"source_id":"source","paragraph":1,"quote":body}]},
                        {"key":"aftermath","title":"Последствия падения башни","summary":"Мира вернулась через час после падения башни","time":{"relative_to":"fall"},"evidence":[{"source_id":"source","paragraph":1,"quote":body}]}
                    ],
                    "relations":[],
                    "review_notes":[]
                }),
                PromptStage::Review => json!({"decisions":[],"unresolved":[]}),
            })
        }).unwrap();
        assert_eq!(draft.packet.records.len(), 3);
        for event in &draft.packet.records[1..] {
            let relative = event.relative.as_ref().unwrap();
            assert_eq!(relative.key, "card-1");
            assert_eq!(relative.order, RelativeOrder::After);
        }
    }

    #[test]
    fn does_not_infer_relative_order_from_anchor_alone() {
        let body = "Костя вышел из квартиры 25 июня 2026 года.";
        let draft = analyze(body, &PromptOverrides::default(), 8192, None, |stage, _, _, _, _, _| {
            Ok(match stage {
                PromptStage::Catalog => json!({"cards":[],"review_notes":[]}),
                PromptStage::Chronology => json!({
                    "events":[
                        {"key":"fall","title":"Падение башни","summary":"Башня упала","time":{},"evidence":[{"source_id":"source","paragraph":1,"quote":body}]},
                        {"key":"return","title":"Выход из квартиры","summary":"Костя вышел из квартиры","time":{"label":"25 июня 2026 года","relative_to":"fall"},"evidence":[{"source_id":"source","paragraph":1,"quote":body}]}
                    ],
                    "relations":[],
                    "review_notes":[]
                }),
                PromptStage::Review => json!({"decisions":[],"unresolved":[]}),
            })
        }).unwrap();
        assert_eq!(draft.packet.records.len(), 2);
        assert!(draft.packet.records[1].relative.is_none());
    }

    #[test]
    fn verifies_quotes_and_requires_selected_link_endpoints() {
        let body = "Mira Vale is a cartographer in Lyren.\n\nMira arrived in 415.";
        let excerpt =
            |paragraph, quote| json!({"source_id":"source","paragraph":paragraph,"quote":quote});
        let mut stages = Vec::new();
        let draft = analyze(body, &PromptOverrides::default(), 8192, None, |stage, _, input, _, _, _| {
            stages.push(stage);
            assert_eq!(input["paragraphs"][1]["paragraph"], 2);
            Ok(match stage {
                PromptStage::Catalog => json!({"cards":[
                    {"kind":"character","title":"Mira Vale","aliases":[],"facts":[
                        {"field":"Занятие","value":"Картограф","status":"stated","evidence":[excerpt(1,"is a cartographer")]},
                        {"field":"Титул","value":"Королева","status":"stated","evidence":[excerpt(1,"is a queen")]}
                    ]},
                    {"kind":"place","title":"Lyren","aliases":[],"facts":[
                        {"field":"Описание","value":"Место работы Миры","status":"stated","evidence":[excerpt(1,"in Lyren")]}
                    ]}
                ],"review_notes":[]}),
                PromptStage::Chronology => json!({
                    "events":[{"key":"arrival","title":"Прибытие Миры","summary":"Мира прибыла в 415 году",
                        "time":{"calendar_year":415},"evidence":[excerpt(2,"Mira arrived in 415")]}],
                    "relations":[{"from":"card-1","to":"card-2","label":"работает в","directed":true,
                        "end_status":"unknown","evidence":[excerpt(1,"cartographer in Lyren")]}],
                    "review_notes":[]}),
                PromptStage::Review => json!({"decisions":[{"key":"card-1","decision":"accept","reason":"Подтверждена профессия."}],"unresolved":[]}),
            })
        }).unwrap();
        assert_eq!(stages, PromptStage::ALL);
        assert_eq!(draft.packet.records.len(), 3);
        assert_eq!(draft.packet.relations.len(), 1);
        assert_eq!(draft.packet.facts.len(), 2);
        assert!(draft
            .packet
            .facts
            .iter()
            .all(|fact| fact.claim.field != "Титул"));
        assert_eq!(draft.packet.records[2].year, Some(415));
        assert!(draft.review["card-1"].contains("Подтверждена профессия"));
        assert!(draft.selected(&HashSet::from(["link-1".into()])).is_err());
        assert_eq!(
            draft
                .selected(&HashSet::from([
                    "card-1".into(),
                    "card-2".into(),
                    "link-1".into()
                ]))
                .unwrap()
                .relations
                .len(),
            1
        );
    }

    #[test]
    fn reopens_partial_review_and_commits_remaining_links_without_duplicates() {
        use crate::{analysis_history::SavedDraft, storage::Archive};

        let body = "Mira met Tomas.";
        let proof = json!({"source_id":"source","paragraph":1,"quote":body});
        let draft = analyze(body, &PromptOverrides::default(), 8192, None, |stage, _, _, _, _, _| {
            Ok(match stage {
                PromptStage::Catalog => json!({"cards":[
                    {"kind":"character","title":"Mira","aliases":[],"facts":[
                        {"field":"Identity","value":"Mira","status":"stated","evidence":[proof]}
                    ]},
                    {"kind":"character","title":"Tomas","aliases":[],"facts":[
                        {"field":"Identity","value":"Tomas","status":"stated","evidence":[proof]}
                    ]}
                ],"review_notes":[]}),
                PromptStage::Chronology => json!({"events":[], "relations":[
                    {"from":"card-1","to":"card-2","label":"met","directed":true,"end_status":"unknown","evidence":[proof]}
                ],"review_notes":[]}),
                PromptStage::Review => json!({"decisions":[],"unresolved":[]}),
            })
        }).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("projects");
        let archive = Archive::new(root.clone()).unwrap();
        let project = archive.create("World".into(), "".into(), false).unwrap();
        let mut item = SavedDraft {
            id: "analysis-1".into(),
            title: "Chapter one".into(),
            body: body.into(),
            source_id: None,
            draft,
            excluded: HashSet::new(),
            saved: HashSet::new(),
            resolved: HashMap::new(),
        };
        assert_eq!(item.draft.packet.records.len(), 2);
        assert_eq!(item.draft.packet.relations.len(), 1);
        item.draft.notes.push("Keep these review notes".into());
        archive.create_analysis_draft(&project.id, &item).unwrap();
        let excluded = HashSet::from(["card-2".into()]);
        archive
            .set_analysis_excluded(&project.id, &item.id, &excluded)
            .unwrap();
        let keys = item
            .draft
            .ready_keys(HashSet::from(["card-1".into(), "link-1".into()]), &[]);
        assert_eq!(keys, HashSet::from(["card-1".into()]));
        let reviewed = item.draft.selected(&keys).unwrap();
        let first = archive
            .apply_analysis_draft(&project.id, &item, reviewed.clone(), &keys)
            .unwrap();
        assert!(archive
            .apply_analysis_draft(&project.id, &item, reviewed, &keys)
            .is_err());
        drop(archive);
        let archive = Archive::new(root).unwrap();
        let item = archive.analysis_draft(&project.id, &item.id).unwrap();
        assert_eq!(item.excluded, excluded);
        assert_eq!(item.saved, keys);
        assert_eq!(item.source_id.as_deref(), Some(first.source_id.as_str()));
        assert!(item
            .draft
            .notes
            .iter()
            .any(|note| note == "Keep these review notes"));
        let saved_card = &item.draft.packet.records[0];
        let resolved = [ReviewedReference {
            key: saved_card.key.clone(),
            record_id: item.resolved[&saved_card.key].clone(),
            kind: saved_card.kind,
            title: saved_card.title.clone(),
            evidence: saved_card.evidence[0].clone(),
        }];
        let keys = item
            .draft
            .ready_keys(HashSet::from(["card-2".into(), "link-1".into()]), &resolved);
        let reviewed = item.draft.selected_with_resolved(&keys, &resolved).unwrap();
        let second = archive
            .apply_analysis_draft(&project.id, &item, reviewed, &keys)
            .unwrap();
        assert_eq!(first.source_id, second.source_id);
        let world = archive.world(&project.id).unwrap();
        assert_eq!(
            (
                world.records.len(),
                world.relations.len(),
                world.sources.len()
            ),
            (2, 1, 1)
        );
        let package = folder.path().join("with-draft.writerproj");
        archive
            .export_package(&project.id, &package, serde_json::Value::Null)
            .unwrap();
        let target = Archive::new(folder.path().join("recipient")).unwrap();
        let imported = target.import_project(&package).unwrap();
        let item = target
            .analysis_draft(&imported.project.id, &item.id)
            .unwrap();
        assert_eq!(item.saved.len(), 3);
        target
            .delete_analysis_draft(&imported.project.id, &item.id)
            .unwrap();
        assert!(target
            .analysis_drafts(&imported.project.id)
            .unwrap()
            .is_empty());
        assert_eq!(target.world(&imported.project.id).unwrap().records.len(), 2);
    }

    #[test]
    fn keeps_original_paragraph_numbers_when_splitting_text() {
        let body = format!("{}\n\nКороткая заметка.", "Картограф ".repeat(120));
        let segments = scenes::split(&body, 480, &[]);
        assert!(segments.len() > 2);
        assert_eq!(
            segments.last().unwrap().passages.last().unwrap().paragraph,
            2
        );
        assert!(segments
            .iter()
            .flat_map(|part| &part.passages)
            .any(|entry| entry.paragraph == 1 && entry.text.contains("Картограф")));
    }

    #[test]
    fn prior_card_remains_available_by_a_shortened_name() {
        let body = format!(
            "Чёрный куб поглощает страх.\n\n{}\n\nКуб передан Игорю.",
            "Другой разговор. ".repeat(80)
        );
        let scope = AnalysisScope {
            paragraphs: vec![1..=1, 3..=3],
            previous_source: None,
        };
        let mut checked = false;
        analyze_scoped(
            &body,
            &PromptOverrides::default(),
            Some(40960),
            None,
            AnalysisLanguage::Source,
            AnalysisOptions {
                preset: AnalysisPreset::Quick,
                fragment_kib: Some(12),
                parallel_slots: Some(1),
                ..AnalysisOptions::default()
            },
            &scope,
            |stage, _, input, _, index, _| {
                match stage {
                    PromptStage::Catalog => {
                        if input["paragraphs"][0]["paragraph"] == 1 {
                            Ok(json!({"cards":[{
                                "kind":"lore","title":"Чёрный куб","aliases":[],
                                "facts":[{"field":"Способность","value":"поглощает страх","status":"stated",
                                    "evidence":[{"source_id":"source","paragraph":1,"quote":"Чёрный куб поглощает страх."}]
                                }]
                            }],"review_notes":[]}))
                        } else {
                            Ok(json!({"cards":[],"review_notes":[]}))
                        }
                    }
                    PromptStage::Chronology => {
                        if index == 2 {
                            checked = true;
                            let cards = input["cards"].as_array().unwrap();
                            assert!(cards.iter().any(|card| card["key"] == "card-1"));
                            assert!(cards.iter().any(|card| card["title"] == "Чёрный куб"));
                        }
                        Ok(json!({"events":[],"relations":[],"review_notes":[]}))
                    }
                    PromptStage::Review => Ok(json!({"decisions":[],"unresolved":[]})),
                }
            },
        )
        .unwrap();
        assert!(checked);
    }

    #[test]
    fn model_card_keys_resolve_only_when_unambiguous() {
        let body = "Рассказчик передал Игорю куб.";
        let run = |first: &str, second: &str| {
            let proof = json!({"source_id":"source","paragraph":1,"quote":body});
            analyze(body, &PromptOverrides::default(), 8192, None, |stage, _, _, _, _, _| {
                let card = |key, title| {
                    json!({"key":key,"kind":"character","title":title,"aliases":[],"facts":[{
                        "field":"Действие","value":"передаёт куб","status":"stated","evidence":[proof.clone()]
                    }]})
                };
                Ok(match stage {
                    PromptStage::Catalog => json!({"cards":[card(first, "Рассказчик"), card(second, "Игорь")],"review_notes":[]}),
                    PromptStage::Chronology => json!({"events":[],"relations":[{
                        "from":first,"to":second,"label":"передаёт куб","directed":true,
                        "end_status":"unknown","evidence":[proof]
                    }],"review_notes":[]}),
                    PromptStage::Review => json!({"decisions":[],"unresolved":[]}),
                })
            }).unwrap()
        };
        let draft = run("narrator", "igor");
        assert_eq!(draft.packet.relations.len(), 1);
        assert_eq!(draft.packet.relations[0].from, "card-1");
        assert_eq!(draft.packet.relations[0].to, "card-2");
        assert!(run("shared", "shared").packet.relations.is_empty());
    }

    #[test]
    fn uses_sixteen_kib_fragments_from_40k_context() {
        for (context, repetitions, expected_parts) in [
            (32 * 1024, 512, 2),
            (40 * 1024, 512, 1),
            (40 * 1024, 700, 1),
            (40 * 1024, 1000, 2),
            (64 * 1024, 1000, 2),
        ] {
            let body = "Картограф ".repeat(repetitions);
            let mut catalog_parts = 0;
            analyze(
                &body,
                &PromptOverrides::default(),
                context,
                None,
                |stage, _, input, _, _, total| {
                    if stage == PromptStage::Catalog {
                        assert_eq!(total, expected_parts);
                        let target_bytes: usize = input["paragraphs"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|passage| passage["mode"] == "target")
                            .map(|passage| passage["text"].as_str().unwrap().len())
                            .sum();
                        assert!(target_bytes <= MAX_FRAGMENT_BYTES);
                        catalog_parts += 1;
                        Ok(json!({"cards":[]}))
                    } else {
                        Ok(json!({"events":[],"relations":[]}))
                    }
                },
            )
            .unwrap();
            assert_eq!(catalog_parts, expected_parts);
        }
    }

    #[test]
    fn honors_manual_fragment_size_within_local_context() {
        let body = "Картограф ".repeat(85);
        for (local_context, fragment_kib, expected_parts) in
            [(None, 1, 2), (None, 2, 1), (Some(4096), 2, 2)]
        {
            let mut catalog_parts = 0;
            analyze_with_options(
                &body,
                &PromptOverrides::default(),
                local_context,
                None,
                AnalysisLanguage::Source,
                AnalysisOptions {
                    preset: AnalysisPreset::Quick,
                    fragment_kib: Some(fragment_kib),
                    ..AnalysisOptions::default()
                },
                |stage, _, input, _, _, total| match stage {
                    PromptStage::Catalog => {
                        assert_eq!(total, expected_parts);
                        let target_bytes: usize = input["paragraphs"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|passage| passage["mode"] == "target")
                            .map(|passage| passage["text"].as_str().unwrap().len())
                            .sum();
                        assert!(target_bytes <= usize::from(fragment_kib) * 1024);
                        catalog_parts += 1;
                        Ok(json!({"cards":[]}))
                    }
                    PromptStage::Chronology => Ok(json!({"events":[],"relations":[]})),
                    PromptStage::Review => panic!("quick preset called model review"),
                },
            )
            .unwrap();
            assert_eq!(catalog_parts, expected_parts);
        }
    }

    #[test]
    fn allows_larger_fragments_only_for_api_or_explicit_override() {
        let body = "Картограф ".repeat(1100);
        for (context, preset, parts, fragment_limit) in [
            (None, AnalysisPreset::Quick, 1, None),
            (None, AnalysisPreset::Balanced, 2, None),
            (Some(65536), AnalysisPreset::Quick, 2, None),
            (Some(65536), AnalysisPreset::Quick, 1, Some(24)),
        ] {
            let mut observed = 0;
            analyze_with_options(
                &body,
                &PromptOverrides::default(),
                context,
                None,
                AnalysisLanguage::Source,
                AnalysisOptions {
                    preset,
                    fragment_kib: Some(24),
                    fragment_limit_kib: fragment_limit,
                    ..AnalysisOptions::default()
                },
                |stage, _, _, _, _, _| match stage {
                    PromptStage::Catalog => {
                        observed += 1;
                        Ok(json!({"cards":[]}))
                    }
                    PromptStage::Chronology => Ok(json!({"events":[],"relations":[]})),
                    PromptStage::Review => unreachable!(),
                },
            )
            .unwrap();
            assert_eq!(observed, parts);
        }
    }

    #[test]
    fn presets_control_the_number_and_size_of_review_requests() {
        let body = "Iona is a courier in Lanmere.";
        for (preset, review_batch, review_mixed, expected_batches) in [
            (AnalysisPreset::Quick, None, false, vec![]),
            (AnalysisPreset::Balanced, None, false, vec![8, 6]),
            (AnalysisPreset::Detailed, None, false, vec![4, 4, 4, 2]),
            (AnalysisPreset::Balanced, Some(16), false, vec![14]),
            (AnalysisPreset::Balanced, None, true, vec![12, 2]),
            (AnalysisPreset::Detailed, None, true, vec![8, 4, 2]),
        ] {
            let mut batches = Vec::new();
            analyze_with_options(
                body,
                &PromptOverrides::default(),
                None,
                None,
                AnalysisLanguage::English,
                AnalysisOptions { preset, review_batch, review_mixed, ..AnalysisOptions::default() },
                |stage, _, input, _, _, _| match stage {
                    PromptStage::Catalog => {
                        let facts: Vec<_> = (1..=5).map(|id| json!({
                            "field": format!("Field {id}"), "value":"Courier", "status":"stated",
                            "evidence":[{"source_id":"source","paragraph":1,"quote":body}]
                        })).collect();
                        let tags = json!([{"name":"topic","evidence":[{"source_id":"source","paragraph":1,"quote":body}]}]);
                        Ok(json!({"cards":[
                            {"kind":"character","title":"Iona","aliases":[],"facts":facts.clone(),"tags":tags.clone()},
                            {"kind":"character","title":"Perrin","aliases":[],"facts":facts,"tags":tags}
                        ]}))
                    }
                    PromptStage::Chronology => Ok(json!({"events":[],"relations":[]})),
                    PromptStage::Review => {
                        batches.push(input["candidates"].as_array().unwrap().len());
                        Ok(json!({"decisions":[],"unresolved":[]}))
                    }
                },
            ).unwrap();
            assert_eq!(batches, expected_batches, "{preset:?}");
        }
    }

    #[test]
    fn optional_relation_pass_runs_after_events_and_is_off_by_default() {
        let body = "Iona met Perrin in Lanmere.";
        for (enabled, expected_calls, expected_links) in [(false, 1, 0), (true, 2, 1)] {
            let mut chronology_calls = 0;
            let draft = analyze_with_options(
                body,
                &PromptOverrides::default(),
                Some(8192),
                None,
                AnalysisLanguage::English,
                AnalysisOptions {
                    preset: AnalysisPreset::Quick,
                    relation_pass: enabled,
                    ..AnalysisOptions::default()
                },
                |stage, _, input, _, _, _| {
                    let proof = json!({"source_id":"source","paragraph":1,"quote":body});
                    match stage {
                        PromptStage::Catalog => Ok(json!({"cards":[
                            {"kind":"character","title":"Iona","aliases":[],"facts":[
                                {"field":"Role","value":"Courier","status":"stated","evidence":[proof.clone()]}
                            ]},
                            {"kind":"character","title":"Perrin","aliases":[],"facts":[
                                {"field":"Role","value":"Clerk","status":"stated","evidence":[proof]}
                            ]}
                        ]})),
                        PromptStage::Chronology => {
                            chronology_calls += 1;
                            if input["focus"] == "relationships" {
                                assert_eq!(input["existing_events"].as_array().unwrap().len(), 1);
                                let cards = input["cards"].as_array().unwrap();
                                Ok(json!({"events":[],"relations":[{
                                    "from":cards[0]["key"],"to":"meeting","label":"attends","directed":true,
                                    "end_status":"unknown","evidence":[{"source_id":"source","paragraph":1,"quote":body}]
                                }]}))
                            } else {
                                Ok(json!({"events":[{
                                    "key":"meeting","title":"Meeting","summary":body,"participants":[],"time":{},
                                    "evidence":[{"source_id":"source","paragraph":1,"quote":body}]
                                }],"relations":[]}))
                            }
                        }
                        PromptStage::Review => unreachable!(),
                    }
                },
            ).unwrap();
            assert_eq!(chronology_calls, expected_calls);
            assert_eq!(draft.packet.relations.len(), expected_links);
        }
    }

    #[test]
    fn uses_world_aliases_and_existing_events_without_accepting_context_as_evidence() {
        let record = |id: &str, title: &str, kind: Kind, aliases: Vec<String>, archived| Record {
            id: id.into(),
            kind,
            custom_type_id: None,
            title: title.into(),
            summary: "Сведения сохранённой карточки".into(),
            aliases,
            tags: Vec::new(),
            subcategory_id: None,
            properties: BTreeMap::new(),
            facts: Vec::new(),
            timing: Timing::default(),
            source_id: None,
            source_paragraph: None,
            archived,
            updated_at: String::new(),
        };
        let world = World {
            project: Project {
                id: "fixture".into(),
                name: "Проверка".into(),
                description: String::new(),
                sample: false,
            },
            records: vec![
                record(
                    "mira",
                    "Мира Вейл",
                    Kind::Character,
                    vec!["Капитан Мира".into()],
                    false,
                ),
                record("city", "Лирен", Kind::Place, vec![], false),
                record("fall", "Падение башни", Kind::Event, vec![], false),
                record("neighbor", "Башня ветра", Kind::Place, vec![], false),
                record("archived", "Капитан Мира", Kind::Character, vec![], true),
                record("unrelated", "Орден моря", Kind::Organization, vec![], false),
            ],
            relations: vec![Relation {
                id: "link".into(),
                source_id: "fall".into(),
                target_id: "neighbor".into(),
                label: "произошло в".into(),
                directed: true,
                start_event_id: None,
                end_event_id: None,
                end_unknown: false,
                evidence: None,
            }],
            sources: Vec::new(),
            subcategories: Vec::new(),
            tags: Vec::new(),
            custom_record_types: Vec::new(),
        };
        let body = "Капитан Мира появилась в Лирене после Падения башни.";
        let draft = analyze(body, &PromptOverrides::default(), 8192, Some(&world), |stage, _, input, _, _, _| {
            let cards = input["project_cards"].as_array().unwrap();
            assert_eq!(cards.len(), 4);
            assert!(cards.iter().any(|entry| entry["title"] == "Мира Вейл" && entry["id"] == "project-1"));
            assert!(cards.iter().all(|entry| entry["title"] != "Орден моря" && entry["title"] != "Капитан Мира"));
            assert_eq!(input["project_relations"][0]["to"], "project-4");
            Ok(match stage {
                PromptStage::Catalog => json!({"cards":[
                    {"kind":"character","title":"Капитан Мира","existing_id":"project-1","aliases":[],"facts":[
                        {"field":"Действие","value":"Появилась в Лирене","status":"stated","evidence":[
                            {"source_id":"source","paragraph":1,"quote":"Капитан Мира появилась в Лирене"}]}
                    ]},
                    {"kind":"lore","title":"Ложная цитата","aliases":[],"facts":[
                        {"field":"Справка","value":"Старый факт","status":"stated","evidence":[
                            {"source_id":"project-1","paragraph":1,"quote":"Сведения сохранённой карточки"}]}
                    ]}
                ],"review_notes":[]}),
                PromptStage::Chronology => {
                    assert!(input["cards"].as_array().unwrap().iter().any(|entry| entry["key"] == "project-3"));
                    json!({"events":[{"key":"return","title":"Возвращение Миры","summary":"Мира появилась после падения башни",
                        "time":{"relative_to":"project-3","order":"after"},"evidence":[{"source_id":"source","paragraph":1,"quote":body}]}],
                        "relations":[{"from":"project-1","to":"project-2","label":"появилась в","directed":true,
                            "end_status":"unknown","evidence":[{"source_id":"source","paragraph":1,"quote":body}]}],"review_notes":[]})
                }
                PromptStage::Review => json!({"decisions":[],"unresolved":[]}),
            })
        }).unwrap();
        assert_eq!(draft.packet.records.len(), 1);
        assert_eq!(
            draft.packet.records[0].relative.as_ref().unwrap().key,
            "project-3"
        );
        assert_eq!(draft.packet.references.len(), 3);
        assert!(draft
            .packet
            .references
            .iter()
            .any(|entry| entry.record_id == "mira"));
        let first = &draft.packet.records[0].key;
        assert!(draft.selected(&HashSet::from([first.clone()])).is_err());
        let selected = draft
            .selected(&HashSet::from([
                first.clone(),
                "project-1".into(),
                "project-2".into(),
                "project-3".into(),
                "link-1".into(),
            ]))
            .unwrap();
        assert_eq!(selected.relations.len(), 1);
        assert_eq!(selected.records.len(), 1);
        let added = draft.selected(&HashSet::from(["fact-1".into()])).unwrap();
        assert_eq!(added.references[0].record_id, "mira");
        assert_eq!(added.facts[0].claim.value, "Появилась в Лирене");
    }

    #[test]
    fn recovers_a_missed_scene_ending_without_extracting_neighbor_context() {
        let body = concat!(
            "Глава 1\nДина подошла к двери.\nОна отодвинула засов.\n",
            "Взяли образец, чтобы осмотреть его позже. Нашли свинец.\n",
            "Глава 2\nСнаружи ждал проводник."
        );
        let quote =
            |paragraph, quote| json!({"source_id":"source","paragraph":paragraph,"quote":quote});
        let draft = analyze(body, &PromptOverrides::default(), 8192, None, |stage, _, input, _, _, _| {
            Ok(match stage {
                PromptStage::Catalog => json!({"cards":[]}),
                PromptStage::Chronology if input["focus"] == "scene_outcome" => {
                    assert_eq!(input["outcome_target_from"], 4);
                    assert!(input["paragraphs"].as_array().unwrap().iter().any(|p| p["paragraph"] == 2 && p["mode"] == "context"));
                    json!({"events":[
                        {"key":"event","title":"Найдены слитки","summary":"За дверью оказались слитки свинца.",
                            "time":{},"evidence":[quote(4,"Нашли свинец.")]},
                        {"key":"neighbor","title":"Встреча","summary":"Проводник ждал снаружи.",
                            "time":{},"evidence":[quote(6,"Снаружи ждал проводник.")]}
                    ],"relations":[]})
                }
                PromptStage::Chronology if input["scene"] == 1 => json!({
                    "events":[{"key":"event","title":"Подход","summary":"Дина подошла к двери.","time":{},
                        "evidence":[quote(2,"Дина подошла к двери.")]},
                        {"key":"plan","title":"План осмотра","summary":"Осмотр образца намечен на потом.",
                            "status":"planned","time":{},"evidence":[quote(4,"осмотреть его позже")]}],
                    "relations":[]
                }),
                PromptStage::Chronology => json!({"events":[],"relations":[]}),
                PromptStage::Review => json!({"decisions":[]}),
            })
        }).unwrap();
        let titles: Vec<_> = draft
            .packet
            .records
            .iter()
            .map(|record| record.title.as_str())
            .collect();
        assert_eq!(titles, ["Подход", "План осмотра", "Найдены слитки"]);
    }

    #[test]
    fn recovers_middle_events_in_source_order_with_only_target_evidence() {
        let body = concat!(
            "Дина вышла на площадь.\nОна прошла под аркой.\nВетра не было.\n",
            "Камни ещё хранили тепло.\nФонарь горел над аркой.\nПлощадь затопило светом.\n",
            "На балкон поднялся староста.\nЗазвонил колокол.\nТолпа затихла.\n",
            "Дверь ратуши закрылась.\nДина отошла от толпы.\nОна направилась к мосту.\n",
            "Стража осталась у входа.\nНа набережной потемнело.\nДина вернулась домой."
        );
        let quote = |paragraph, quote| json!({"source_id":"source","paragraph":paragraph,"quote":quote});
        let draft = analyze_with_options(
            body, &PromptOverrides::default(), Some(40960), None, AnalysisLanguage::Source,
            AnalysisOptions { fragmentation: FragmentationMode::SemanticBalanced, ..AnalysisOptions::default() },
            |stage, _, input, _, _, _| Ok(match stage {
                PromptStage::Catalog => {
                    assert_eq!(input["coverage_ranges"], json!([[1, 5], [6, 10], [11, 15]]));
                    json!({"cards":[]})
                }
                PromptStage::Chronology if input["focus"] == "coverage_gaps" => {
                    assert_eq!(input["coverage_ranges"], json!([[6, 10]]));
                    assert!(input["paragraphs"].as_array().unwrap().iter().any(|row| {
                        row["paragraph"] == 11 && row["mode"] == "context"
                    }));
                    json!({"events":[
                        {"key":"bell","title":"Звон","summary":"Зазвонил колокол.","time":null,
                            "evidence":[quote(8,"Зазвонил колокол."),quote(11,"Дина отошла от толпы.")]},
                        {"key":"other","title":"Уход","summary":"Дина отошла от толпы.","time":{},
                            "evidence":[quote(11,"Дина отошла от толпы.")]}
                    ],"relations":[]})
                }
                PromptStage::Chronology => json!({"events":[
                    {"key":"square","title":"Площадь","summary":"Дина вышла на площадь.","time":{},
                        "evidence":[quote(1,"Дина вышла на площадь.")]},
                    {"key":"lights","title":"Освещение","summary":"Площадь затопило светом.",
                        "evidence":[quote(6,"Площадь затопило светом.")]},
                    {"key":"home","title":"Возвращение","summary":"Дина вернулась домой.","time":{},
                        "evidence":[quote(15,"Дина вернулась домой.")]}
                ],"relations":[]}),
                PromptStage::Review => json!({"decisions":[]}),
            }),
        ).unwrap();
        let recovered = &draft.packet.records[2];
        assert_eq!(draft.packet.records.len(), 4);
        assert_eq!(recovered.title, "Звон");
        assert_eq!(recovered.year, None);
        assert!(recovered.time_label.is_empty());
        assert_eq!(recovered.evidence.len(), 1);
        assert_eq!(recovered.evidence[0].paragraph, 8);
    }

    #[test]
    fn a_late_anchor_does_not_cover_a_substantial_earlier_middle() {
        let body = (1..=18).map(|paragraph| {
            format!("Paragraph {paragraph}. {}", "The crowd waited outside the town hall as more people arrived. ".repeat(5))
        }).collect::<Vec<_>>().join("\n");
        let parts = scenes::split_balanced(&body, 12288, &[]);
        assert_eq!(parts.len(), 1);
        let event = |paragraph| json!({
            "key": format!("event-{paragraph}"), "title": "Town hall", "summary": "The crowd waited.",
            "time": null, "evidence": [{"source_id":"source", "paragraph":paragraph,
                "quote": format!("Paragraph {paragraph}.")}],
        });
        assert_eq!(uncovered_middle(&parts[0].passages, &json!({"events":[event(11)]})), Some(7..=9));
        assert_eq!(uncovered_middle(&parts[0].passages, &json!({"events":[event(8), event(11)]})), None);
    }

    #[test]
    fn quick_semantic_parts_check_the_middle_in_existing_requests() {
        let detail = "The gate was locked even though the lamp indicated it was open.";
        let description = "Several travellers crossed the square and waited near the gate without seeing another person. ".repeat(3);
        let body = (1..=33)
            .map(|paragraph| {
                if paragraph == 16 {
                    format!("{description}{detail} {description}")
                } else {
                    format!("Paragraph {paragraph} in the manuscript.")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut stages = Vec::new();
        analyze_with_options(
            &body, &PromptOverrides::default(), Some(40960), None, AnalysisLanguage::Source,
            AnalysisOptions { preset: AnalysisPreset::Quick, fragmentation: FragmentationMode::SemanticBalanced,
                ..AnalysisOptions::default() },
            |stage, prompt, input, schema, _, _| {
                stages.push(stage);
                assert_eq!(input["coverage_ranges"], json!([[1, 6], [7, 13], [14, 19], [20, 26], [27, 33]]));
                assert_eq!(input["interior_quotes"], json!([[16, detail]]));
                assert!(input.get("focus").is_none());
                assert!(prompt.contains("stated time, amount or limit"));
                if stage == PromptStage::Chronology {
                    let required = schema["properties"]["events"]["items"]["required"]
                        .as_array().unwrap();
                    assert!(!required.contains(&json!("time")));
                }
                Ok(match stage {
                    PromptStage::Catalog => json!({"cards":[]}),
                    PromptStage::Chronology => json!({"events":[],"relations":[]}),
                    PromptStage::Review => panic!("a new quick pass needs no model review"),
                })
            },
        ).unwrap();
        assert_eq!(stages, [PromptStage::Catalog, PromptStage::Chronology]);
    }

    #[test]
    fn restores_an_elliptical_quote_only_from_unique_target_anchors() {
        let text = "Сторож открыл ворота. Снаружи уже стемнело. Последний караван въехал во двор.";
        let passage = Passage { paragraph: 4, text, mode: "target" };
        let check = |quote: &str, passages: &[Passage<'_>]| Quote {
            source_id: SOURCE_KEY.into(), paragraph: 4, quote: quote.into(),
        }.checked(passages).map(|excerpt| excerpt.quote);
        assert_eq!(check("Сторож открыл ворота… Последний караван въехал во двор.", &[passage]), Some(text.into()));
        assert_eq!(check("Сторож открыл ворота...", &[passage]), Some("Сторож открыл ворота".into()));
        assert_eq!(check("Сторож открыл ворота... Несуществующая часть цитаты.", &[passage]), None);
        assert_eq!(check("Последний караван въехал во двор... Сторож открыл ворота", &[passage]), None);
        assert_eq!(check("Сторож открыл ворота... Последний караван въехал во двор.",
            &[Passage { mode: "context", ..passage }]), None);
        assert_eq!(check("Сторож открыл ворота... Последний караван въехал во двор.", &[
            Passage { text: "Сторож открыл ворота.", ..passage },
            Passage { paragraph: 5, text: "Последний караван въехал во двор.", ..passage },
        ]), None);
        let repeated = format!("Сторож открыл ворота. Затем {text}");
        assert_eq!(check("Сторож открыл ворота... Последний караван въехал во двор.",
            &[Passage { text: &repeated, ..passage }]), None);
    }

    #[test]
    fn overlapping_aliases_require_an_explicit_choice_and_each_fact_is_reviewed() {
        let record = |id: &str, title: &str| Record {
            id: id.into(),
            kind: Kind::Character,
            title: title.into(),
            aliases: vec!["Клён".into()],
            custom_type_id: None,
            subcategory_id: None,
            summary: String::new(),
            tags: vec![],
            properties: BTreeMap::new(),
            facts: vec![],
            timing: Timing::default(),
            source_id: None,
            source_paragraph: None,
            archived: false,
            updated_at: String::new(),
        };
        let mut world = World {
            project: Project {
                id: "p".into(),
                name: "Проверка".into(),
                description: String::new(),
                sample: false,
            },
            records: vec![record("first", "Борис"), record("second", "Матвей")],
            sources: vec![],
            relations: vec![],
            tags: vec![],
            subcategories: vec![],
            custom_record_types: vec![],
        };
        let source = "На переправе Клён получил паёк и карту.";
        let mut draft = analyze(source, &PromptOverrides::default(), 8192, Some(&world), |stage, _, input, _, _, _| {
            Ok(match stage {
                PromptStage::Catalog => json!({"cards":[{
                    "title":"Клён","kind":"character","existing_id":"project-1","aliases":[],
                    "facts":[
                        {"field":"Предмет","value":"Паёк","status":"stated","evidence":[{"source_id":"source","paragraph":1,"quote":source}]},
                        {"field":"Предмет","value":"Карта","status":"stated","evidence":[{"source_id":"source","paragraph":1,"quote":source}]}
                    ]
                }]}),
                PromptStage::Chronology => json!({"events":[],"relations":[]}),
                PromptStage::Review => {
                    let candidates = input["candidates"].as_array().unwrap();
                    assert_eq!(candidates.iter().filter(|item| item["kind"] == "fact").count(), 2);
                    assert!(candidates.iter().any(|item| item["subject"] == "Клён" && item["value"] == "Карта"));
                    json!({"decisions":[{"key":"fact-1","decision":"accept","evidence":[{"source_id":"source","paragraph":1,"quote":source}]},{"key":"fact-2","decision":"needs_review"}]})
                }
            })
        }).unwrap();
        world.records[1].aliases.clear();
        draft.match_project(&world);
        assert_eq!(draft.identity_choices["card-1"].len(), 2);
        assert!(draft.review["fact-1"].contains("подтвердила"));
        assert!(draft.review["fact-2"].contains("проверить"));
        let fact_only = HashSet::from(["fact-1".into()]);
        assert!(draft.selected(&fact_only).is_err());
        let selected = draft
            .selected(&HashSet::from(["choice-card-1-2".into(), "fact-2".into()]))
            .unwrap();
        assert!(selected.records.is_empty());
        assert_eq!(selected.references[0].record_id, "second");
        assert_eq!(selected.facts[0].claim.value, "Карта");
    }

    #[test]
    fn review_cannot_confirm_without_a_checked_quote_or_with_an_unmarked_guess() {
        let passages = [Passage {
            paragraph: 1,
            text: "У мельницы осталась одна лодка, а вторую, наверное, унесло течением.",
            mode: "target",
        }];
        let exact = json!({"source_id":"source","paragraph":1,"quote":passages[0].text});
        let batch = [
            json!({"key":"fact-1","kind":"fact","status":"stated","evidence":[exact]}),
            json!({"key":"fact-2","kind":"fact","status":"stated"}),
            json!({"key":"fact-3","kind":"fact","status":"stated",
                "subject":"лодка","attributed_to":"староста"}),
        ];
        let response = json!({"decisions":[
            {"key":"fact-1","decision":"accept","evidence":[exact]},
            {"key":"fact-2","decision":"accept","evidence":[{"source_id":"source","paragraph":1,"quote":"выдумка"}]},
            {"key":"fact-3","decision":"accept","evidence":[exact]}
        ]});
        let mut messages = HashMap::new();
        apply_review(&mut messages, &batch, &response, &passages);
        assert!(messages["fact-1"].contains("степень достоверности"));
        assert!(messages["fact-2"].contains("нет проверяемой цитаты"));
        assert!(messages["fact-3"].contains("Проверьте атрибуцию"));
    }

    #[test]
    fn indexed_review_requires_an_actual_target_quote_and_preserves_uncertainty() {
        let passages = [
            Passage {
                paragraph: 1,
                text: "Дина заперла ворота.",
                mode: "target",
            },
            Passage {
                paragraph: 2,
                text: "Снаружи ждал проводник.",
                mode: "context",
            },
            Passage {
                paragraph: 3,
                text: "Возможно, Дина забрала ключ.",
                mode: "target",
            },
        ];
        let quote =
            |paragraph, quote| json!({"source_id":"source","paragraph":paragraph,"quote":quote});
        let candidate = json!({"kind":"fact","status":"stated","value":"Заперла ворота","evidence":[
            quote(2, passages[1].text), quote(1, passages[0].text), quote(1, "Цитата выдумана.")
        ]});
        let decision = |index| json!({"decision":"accept","evidence_index":index});
        assert!(verified(&candidate, Some(&decision(2)), &passages));
        for index in [0, 1, 3, 4] {
            assert!(!verified(&candidate, Some(&decision(index)), &passages));
        }
        let doubtful = json!({"kind":"fact","status":"stated","value":"Забрала ключ","evidence":[
            quote(3, "Дина забрала ключ")
        ]});
        assert!(!verified(&doubtful, Some(&decision(1)), &passages));
    }

    #[test]
    fn rechecks_subject_repairs_together_and_blocks_an_unproven_owner() {
        let body = concat!(
            "Рассказчик сообщил: 165-й уровень. Теперь Зулуса не так просто одолеть.\n",
            "Рассказчик запер ворота. У Зулуса есть ключ от склада."
        );
        let quote =
            |paragraph, quote| json!({"source_id":"source","paragraph":paragraph,"quote":quote});
        let fact = |field, value, evidence| json!({"field":field,"value":value,"status":"stated","evidence":[evidence]});
        let mut reviews = 0;
        let mut rechecks = 0;
        let draft = analyze_with_options(
            body, &PromptOverrides::default(), Some(8192), None, AnalysisLanguage::Russian,
            AnalysisOptions { preset: AnalysisPreset::Detailed, fragment_kib: None, ..AnalysisOptions::default() },
            |stage, _, input, _, _, _| match stage {
                PromptStage::Catalog => Ok(json!({"cards":[
                    {"title":"Рассказчик","kind":"character","aliases":[],"facts":[
                        fact("Уровень", "165", quote(1, "165-й уровень")),
                        fact("Репутация", "Неуязвим", quote(1, "не так просто одолеть")),
                        fact("Роль", "Сообщил об уровне", quote(1, "Рассказчик сообщил")),
                        fact("Местоположение", "У ворот", quote(2, "Рассказчик запер ворота"))
                    ]},
                    {"title":"Зулус","kind":"character","aliases":[],"facts":[
                        fact("Действие", "Запер ворота", quote(2, "Рассказчик запер ворота")),
                        fact("Предмет", "Ключ от склада", quote(2, "У Зулуса есть ключ от склада"))
                    ]}
                ]})),
                PromptStage::Chronology => Ok(json!({"events":[],"relations":[]})),
                PromptStage::Review if input["focus"] == "check_revisions" => {
                    rechecks += 1;
                    let candidates = input["candidates"].as_array().unwrap();
                    assert_eq!(candidates.len(), 2);
                    assert_eq!(candidates[0]["subject_key"], "card-2");
                    assert_eq!(candidates[0]["subject"], "Зулус");
                    assert_eq!(candidates[0]["evidence"].as_array().unwrap().len(), 2);
                    assert_eq!(candidates[1]["subject_key"], "card-1");
                    Ok(json!({"decisions":[
                        {"key":"fact-1","decision":"accept","evidence_index":2},
                        {"key":"fact-5","decision":"accept","evidence_index":1}
                    ]}))
                }
                PromptStage::Review => {
                    reviews += 1;
                    assert_eq!(input["review_subjects"]["card-2"]["title"], "Зулус");
                    let decisions: Vec<_> = input["candidates"].as_array().unwrap().iter().filter_map(|item| {
                        match item["key"].as_str()? {
                            "fact-1" => {
                                assert_eq!(item["subject_key"], "card-1");
                                Some(json!({
                                    "key":"fact-1","decision":"reject","wrong_subject":true,
                                    "fact_revision":{"subject_key":"card-2","value":"165","status":"attributed","attributed_to":"Рассказчик"},
                                    "evidence":[quote(1,"165-й уровень"),quote(1,"Теперь Зулуса не так просто одолеть")]
                                }))
                            }
                            "fact-2" => Some(json!({"key":"fact-2","decision":"needs_review","wrong_subject":true,
                                "fact_revision":{"subject_key":"card-2","value":"Неуязвим","status":"stated"},
                                "evidence":[quote(1,"не так просто одолеть")]})),
                            "fact-5" => Some(json!({
                                "key":"fact-5","decision":"needs_review",
                                "correction":"Рассказчик — запер ворота.",
                                "evidence":[quote(2,"Рассказчик запер ворота")]
                            })),
                            _ => None,
                        }
                    }).collect();
                    Ok(json!({"decisions":decisions}))
                }
            },
        ).unwrap();
        assert_eq!((reviews, rechecks), (2, 1));
        assert_eq!(draft.packet.facts[0].record_key, "card-2");
        assert_eq!(draft.packet.facts[0].claim.evidence.len(), 2);
        assert_eq!(draft.packet.facts[4].record_key, "card-1");
        assert!(draft.rejected.contains("fact-2"));
        assert!(draft
            .selected(&HashSet::from(["card-1".into(), "fact-2".into()]))
            .is_err());
        let chosen = HashSet::from(["card-2".into(), "fact-1".into()]);
        let selected = draft.selected(&chosen).unwrap();
        assert_eq!(selected.records[0].title, "Зулус");
        assert_eq!(selected.facts[0].record_key, selected.records[0].key);
    }

    #[test]
    fn separates_role_names_and_checks_direction_participation_and_tags() {
        let body = concat!(
            "Глава 1. Кузница\n",
            "У кузницы Алёна взяла у Ратмира урок фехтования. Северянин-стражник принёс им тренировочные клинки.\n",
            "Глава 2. Мельница\n",
            "Северянин-наблюдатель зажёг фонарь на крыше мельницы."
        );
        let quote =
            |paragraph, text| json!({"source_id":"source","paragraph":paragraph,"quote":text});
        let lesson = "У кузницы Алёна взяла у Ратмира урок фехтования.";
        let guard = "Северянин-стражник принёс им тренировочные клинки.";
        let lookout = "Северянин-наблюдатель зажёг фонарь на крыше мельницы.";
        let result = analyze(body, &PromptOverrides::default(), 8192, None, |stage, _, input, _, _, _| {
            let first = input["scene"] == 1;
            Ok(match stage {
                PromptStage::Catalog if first => json!({"cards":[
                    {"title":"Алёна","kind":"character","aliases":[],"facts":[
                        {"field":"Занятие","value":"Дала урок Ратмиру","status":"stated","evidence":[quote(2,lesson)]}
                    ], "tags":[
                        {"name":"Фехтование","evidence":[quote(2,lesson)]},
                        {"name":"Арка 5","evidence":[quote(2,lesson)]},
                        {"name":"Монархия","evidence":[quote(2,lesson)]}
                    ]},
                    {"title":"Ратмир","kind":"character","aliases":[],"facts":[
                        {"field":"Занятие","value":"Дал урок фехтования","status":"stated","evidence":[quote(2,lesson)]}
                    ]},
                    {"title":"Северянин","kind":"character","aliases":[],"facts":[
                        {"field":"Роль","value":"Стражник","status":"stated","evidence":[quote(2,guard)]}
                    ]}
                ]}),
                PromptStage::Catalog => json!({"cards":[
                    {"title":"Северянин","kind":"character","aliases":[],"facts":[
                        {"field":"Роль","value":"Наблюдатель","status":"stated","evidence":[quote(4,lookout)]}
                    ]}
                ]}),
                PromptStage::Chronology if first => json!({"events":[{
                    "key":"lesson","title":"Урок фехтования","summary":"Ратмир дал Алёне урок.",
                    "participants":["card-1","card-2"],"status":"stated","time":{"chapter":5},"evidence":[quote(2,lesson)]
                }],"relations":[
                    {"from":"card-1","to":"card-2","label":"обучает","directed":true,"end_status":"unknown","evidence":[quote(2,lesson)]}
                ]}),
                PromptStage::Chronology => json!({"events":[],"relations":[]}),
                PromptStage::Review => {
                    let decisions: Vec<_> = input["candidates"].as_array().unwrap().iter().map(|candidate| {
                        match candidate["key"].as_str().unwrap() {
                            "link-1" if input["focus"] == "check_revisions" => {
                                assert_eq!(candidate["from"], "Ратмир");
                                assert_eq!(candidate["to"], "Алёна");
                                json!({"key":"link-1","decision":"accept","evidence":[quote(2,lesson)]})
                            },
                            "link-1" => json!({"key":"link-1","decision":"reject","evidence":[quote(2,lesson)],
                                "relation_revision":{"label":"Обучает фехтованию","directed":true,"reverse":true}}),
                            "fact-1" if input["focus"] == "check_revisions" => {
                                assert_eq!(candidate["value"], "Взяла урок у Ратмира");
                                json!({"key":"fact-1","decision":"accept","evidence":[quote(2,lesson)]})
                            },
                            "fact-1" => json!({"key":"fact-1","decision":"reject","evidence":[quote(2,lesson)],
                                "fact_revision":{"value":"Взяла урок у Ратмира","status":"stated"}}),
                            "link-3" | "tag-2" => json!({"key":candidate["key"],"decision":"needs_review"}),
                            _ => json!({"key":candidate["key"],"decision":"accept","evidence":candidate["evidence"]}),
                        }
                    }).collect();
                    json!({"decisions":decisions})
                }
            })
        }).unwrap();
        assert_eq!(result.packet.records[3].chapter, Some(1));
        assert_eq!(result.packet.relations[0].from, "card-2");
        assert_eq!(result.packet.relations[0].label, "Обучает фехтованию");
        assert_eq!(result.packet.facts[0].claim.value, "Взяла урок у Ратмира");
        assert!(!result.rejected.contains("fact-1"));
        assert!(!result.rejected.contains("link-1"));
        assert!(!result.rejected.contains("link-2"));
        assert!(result.rejected.contains("link-3"));
        assert!(result.rejected.contains("tag-2"));
        assert_eq!(result.packet.tags.len(), 2);
        assert_eq!(result.packet.tags[0].name, "Фехтование");
        let selected = result
            .selected(&HashSet::from(["card-3".into(), "card-5".into()]))
            .unwrap();
        assert_eq!(selected.records.len(), 2);
        assert_ne!(selected.records[0].title, selected.records[1].title);
    }
}
