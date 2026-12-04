use super::{
    project_context::{clip, ProjectCard, ProjectContext},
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
use std::{collections::{BTreeMap, HashMap, HashSet}, ops::RangeInclusive};

pub const MAX_INPUT_BYTES: usize = MAX_SOURCE_BYTES;
pub const MAX_FRAGMENT_KIB: u16 = 12;
const MAX_FRAGMENT_BYTES: usize = MAX_FRAGMENT_KIB as usize * 1024;
const FULL_FRAGMENT_CONTEXT: u32 = 40 * 1024;
const SOURCE_KEY: &str = "source";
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
#[serde(default)]
pub struct AnalysisOptions {
    pub preset: AnalysisPreset,
    pub fragment_kib: Option<u16>,
}

#[derive(Clone, Debug, Default)]
pub struct AnalysisScope {
    pub paragraphs: Vec<RangeInclusive<u32>>,
    pub previous_source: Option<String>,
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
        (self.source_id == SOURCE_KEY
            && !self.quote.trim().is_empty()
            && passages.iter().any(|entry| {
                entry.paragraph == self.paragraph
                    && entry.mode == "target"
                    && entry.text.contains(&self.quote)
            }))
        .then_some(Excerpt {
            paragraph: self.paragraph,
            quote: self.quote,
        })
    }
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
    time: EventTime,
    evidence: Vec<Quote>,
    #[serde(default)]
    tags: Vec<Tag>,
}

#[derive(Deserialize)]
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
    value: String,
    status: ClaimStatus,
    attributed_to: Option<String>,
    time: Option<String>,
}

enum Revision {
    Relation(usize, ReviewedRelation),
    Fact(usize, Claim),
}

impl Revision {
    fn apply(self, draft: &mut AnalysisDraft) {
        match self {
            Self::Relation(index, relation) => draft.packet.relations[index] = relation,
            Self::Fact(index, claim) => draft.packet.facts[index].claim = claim,
        }
    }

    fn proposed(
        candidate: &Value,
        decision: &Value,
        passages: &[Passage<'_>],
        draft: &AnalysisDraft,
    ) -> Option<(Self, Value)> {
        let key = candidate["key"].as_str()?;
        let proof = quotes(decision, passages).next()?;
        let mut revised = candidate.clone();
        revised["evidence"] = json!(review_evidence(std::slice::from_ref(&proof), passages));
        if candidate["kind"] == "relation" {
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
        let revision: FactRevision =
            serde_json::from_value(decision["fact_revision"].clone()).ok()?;
        let index = proposal_index(key, "fact-")?;
        let previous = &draft.packet.facts.get(index)?.claim;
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
        let claim = Claim {
            field: previous.field.clone(),
            value: revision.value.trim().into(),
            status: revision.status,
            attributed_to: revision.attributed_to,
            time: revision.time,
            evidence: vec![proof],
        };
        if previous == &claim {
            return None;
        }
        revised["value"] = json!(claim.value);
        revised["status"] = json!(claim.status);
        revised["attributed_to"] = json!(claim.attributed_to);
        revised["time"] = json!(claim.time);
        Some((Self::Fact(index, claim), revised))
    }
}

fn proposal_index(key: &str, prefix: &str) -> Option<usize> {
    key.strip_prefix(prefix)?
        .parse::<usize>()
        .ok()?
        .checked_sub(1)
}

pub struct AnalysisDraft {
    pub packet: ReviewedAnalysis,
    pub notes: Vec<String>,
    pub review: HashMap<String, String>,
    pub identity_choices: BTreeMap<String, Vec<ReviewedReference>>,
    pub rejected: HashSet<String>,
    used_titles: HashSet<(String, String)>,
}

impl AnalysisDraft {
    fn new() -> Self {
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
        }
    }

    pub fn relation_key(index: usize) -> String {
        format!("link-{}", index + 1)
    }

    pub fn choice_key(record_key: &str, index: usize) -> String {
        format!("choice-{record_key}-{}", index + 1)
    }

    /// Resolve cards added since analysis started, without changing their draft keys.
    pub fn match_project(&mut self, world: &World) {
        let context = ProjectContext::new(world);
        self.used_titles = world
            .records
            .iter()
            .map(|record| (record.kind.as_str().into(), catalog_key(&record.title)))
            .collect();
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
    analyze_scoped(body, prompts, local_context, world, language, options, &AnalysisScope::default(), infer)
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
    if body.trim().is_empty() || body.len() > MAX_INPUT_BYTES {
        return Err("Введите текст объёмом от одного абзаца до 8 МиБ.".into());
    }
    let budget = options.fragment_kib.map_or_else(
        || fragment_budget(local_context.unwrap_or(8192)),
        |kib| {
            let limit = options.preset.max_fragment_kib(local_context.is_none());
            let requested = usize::from(kib.clamp(1, limit)) * 1024;
            local_context.map_or(requested, |context| requested.min(fragment_budget(context)))
        },
    );
    let revisiting = scope.previous_source.is_some();
    let review_batch = match (options.preset, revisiting) {
        (AnalysisPreset::Quick, false) => usize::MAX,
        (AnalysisPreset::Detailed, _) => 4,
        _ => 8,
    };
    let chunks = scenes::split(body, budget, &scope.paragraphs);
    if chunks.iter().all(|part| part.passages.is_empty()) {
        return Err("В выбранных главах нет текста.".into());
    }
    let chapter_headings = scenes::chapter_headings(body);
    let project = world.map(ProjectContext::new);
    let compact = local_context.is_some_and(|context| context < 8192);
    let mut draft = AnalysisDraft::new();
    let mut names = HashMap::<(String, String, Option<u32>), usize>::new();
    let mut links = HashSet::new();
    let mut discarded = 0;
    for (index, part) in chunks.iter().enumerate() {
        let passages = &part.passages;
        let mut targets = passages.iter().filter(|line| line.mode == "target");
        let anchor = scope.previous_source.as_deref().zip(targets.next().map(|first| {
            first.paragraph..=targets.next_back().map_or(first.paragraph, |last| last.paragraph)
        }));
        let project_cards = project.as_ref().map_or_else(Vec::new, |project| {
            project.select(
                passages.iter().map(|line| line.text),
                if compact { 3 } else if revisiting { 10 } else { 6 },
                anchor,
            )
        });
        let mut base = json!({"source_id": SOURCE_KEY, "paragraphs": passages, "language": language.label(),
                "scene": part.scene, "ends_scene": part.ends_scene});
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
        let mut run = |stage, input: &Value| {
            let mut instruction = format!("{}\n\n{LANGUAGE_RULE}", prompts.system_prompt(stage));
            let checks: &[&str] = match stage {
                PromptStage::Catalog => &[PLACE_RULE, quality::IDENTITY, quality::TAGS],
                PromptStage::Chronology => &[EVENT_KEY_RULE, quality::RELATIONS, quality::TAGS],
                PromptStage::Review => &[quality::REVIEW],
            };
            for rule in checks {
                instruction.push('\n');
                instruction.push_str(rule);
            }
            if revisiting {
                instruction.push('\n');
                instruction.push_str(match stage {
                    PromptStage::Review => "Check proposed refinements against the exact target paragraphs. Saved claims are prior readings; verify any agreement or conflict against the source.",
                    _ => REANALYSIS_RULE,
                });
            }
            infer(
                stage,
                &instruction,
                input,
                &schema(stage),
                index + 1,
                chunks.len(),
            )
        };
        let catalog = run(PromptStage::Catalog, &base)?;
        push_notes(&mut draft.notes, &catalog, passages);
        let mut cards = Vec::<String>::new();
        let mut current_facts = Vec::new();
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
            for claim in claims {
                if revisiting && already_known_claim(&draft, &project_cards, &key, &claim) {
                    continue;
                }
                if !draft
                    .packet
                    .facts
                    .iter()
                    .any(|fact| fact.record_key == key && fact.claim == claim)
                {
                    let fact_key = format!("fact-{}", draft.packet.facts.len() + 1);
                    current_facts.push(fact_key.clone());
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
        let references: Vec<_> = draft
            .packet
            .records
            .iter()
            .rev()
            .filter(|entry| {
                cards.contains(&entry.key)
                    || entry.kind == Kind::Event
                    || passages
                        .iter()
                        .any(|line| catalog_key(line.text).contains(&catalog_key(&entry.title)))
            })
            .take(20)
            .map(|entry| json!({"key":entry.key,"title":entry.title,"kind":entry.kind}))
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
        let mut timeline = run(PromptStage::Chronology, &stage_input)?;
        if let Some((tail, end)) = (revisiting || options.preset != AnalysisPreset::Quick)
            .then(|| uncovered_tail(part, &timeline))
            .flatten()
        {
            let mut followup = stage_input.clone();
            followup["focus"] = json!("scene_outcome");
            followup["existing_events"] = json!(array(&timeline, "events")
                .ok()
                .into_iter()
                .flatten()
                .map(|event| json!({"title":event["title"],"summary":event["summary"]}))
                .collect::<Vec<_>>());
            followup["outcome_target_from"] = json!(tail);
            for paragraph in followup["paragraphs"].as_array_mut().into_iter().flatten() {
                if paragraph["paragraph"]
                    .as_u64()
                    .is_some_and(|number| !(u64::from(tail)..=u64::from(end)).contains(&number))
                {
                    paragraph["mode"] = json!("context");
                }
            }
            match run(PromptStage::Chronology, &followup) {
                Ok(recovery) => recover_outcome(&mut timeline, &recovery, passages, tail..=end),
                Err(error) => draft.notes.push(format!(
                    "Проверка итога сцены {} завершилась ошибкой. {error}",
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
                Some((key.clone(), (key, kind)))
            })
            .collect();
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
                || !fits(&event.title, 120)
                || !fits(&event.summary, 1200)
                || event.key.trim().is_empty()
                || known.contains_key(&event.key)
            {
                discarded += 1;
                continue;
            }
            let mut entry = entry(Kind::Event, event.title.trim(), event.summary, evidence);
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
            entry.year = event.time.calendar_year.filter(|year| {
                entry
                    .evidence
                    .iter()
                    .any(|excerpt| has_number(&excerpt.quote, *year as i64))
            });
            entry.chapter = chapter_headings
                .range(..=entry.evidence[0].paragraph)
                .next_back()
                .map(|(_, chapter)| *chapter);
            if entry.year != event.time.calendar_year
                || event
                    .time
                    .chapter
                    .is_some_and(|chapter| entry.chapter != Some(chapter))
            {
                draft.notes.push(format!(
                    "«{}» — предложенный год или номер главы не виден в приведённых цитатах.",
                    entry.title
                ));
            }
            entry.time_label = event
                .time
                .label
                .filter(|label| fits(label, 240))
                .unwrap_or_default();
            let proof = entry.evidence[0].clone();
            if let Some(prior) = project_cards.iter().find(|saved| {
                revisiting && saved.record.kind == Kind::Event
                    && saved.record.source_id == scope.previous_source
                    && entry.evidence.iter().any(|excerpt| Some(excerpt.paragraph) == saved.record.source_paragraph)
                    && catalog_key(&saved.record.title) == catalog_key(&entry.title)
            }) {
                register_reference(&mut draft, prior, &proof);
                let key = prior.key.clone();
                if let Some(value) = event.clarification.filter(|value| fits(value, 1200)) {
                    let claim = Claim {
                        field: "Уточнение события".into(),
                        value,
                        status: event.status.unwrap_or(ClaimStatus::Stated),
                        attributed_to: event.attributed_to.clone().filter(|text| fits(text, 120)),
                        time: None,
                        evidence: entry.evidence,
                    };
                    if (claim.status != ClaimStatus::Attributed || claim.attributed_to.is_some())
                        && !already_known_claim(&draft, &project_cards, &key, &claim)
                    {
                        let fact_key = format!("fact-{}", draft.packet.facts.len() + 1);
                        current_facts.push(fact_key.clone());
                        draft.packet.facts.push(ReviewedFact { key: fact_key, record_key: key.clone(), claim });
                    }
                }
                add_tags(&mut draft.packet.tags, &key, event.tags, passages, world);
                known.insert(event.key, (key, Kind::Event));
                continue;
            }
            let possible_match = project_cards.iter().copied().find(|saved| {
                revisiting && saved.record.kind == Kind::Event
                    && event.existing_id.as_deref() == Some(saved.key.as_str())
                    && saved.record.source_id == scope.previous_source
                    && entry.evidence.iter().any(|excerpt| Some(excerpt.paragraph) == saved.record.source_paragraph)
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
            if let Some((relative, order)) = event.time.relative_to.zip(event.time.order) {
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
                    if let Some(event) = draft
                        .packet
                        .records
                        .iter_mut()
                        .find(|entry| entry.key == key)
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
        let mut new_edges = Vec::new();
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
                from: from.clone(),
                to: to.clone(),
                label: label.to_owned(),
                directed: edge.directed,
                start,
                end_unknown: end.is_none() && edge.end_status != "ongoing",
                end,
                evidence,
            });
            new_edges.push(key);
        }
        let timeline_edges = new_edges.len();
        let first = draft.packet.relations.len() - timeline_edges;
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
                new_edges.push(AnalysisDraft::relation_key(draft.packet.relations.len()));
                draft.packet.relations.push(ReviewedRelation {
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
        let titles: HashMap<_, _> = draft
            .packet
            .records
            .iter()
            .map(|r| (r.key.as_str(), r.title.as_str()))
            .chain(
                draft
                    .packet
                    .references
                    .iter()
                    .map(|r| (r.key.as_str(), r.title.as_str())),
            )
            .collect();
        let title = |key: &str| titles.get(key).copied();
        let candidates: Vec<_> = draft.packet.facts.iter().filter(|fact| current_facts.contains(&fact.key))
            .map(|fact| {
                let tracked = draft.packet.references.iter().find(|reference| reference.key == fact.record_key)
                    .and_then(|reference| world.and_then(|world| world.records.iter().find(|record| record.id == reference.record_id)));
                let known_values: Vec<_> = tracked.into_iter()
                    .flat_map(|record| record.facts.iter().map(|item| &item.claim)
                        .filter(|claim| catalog_key(&claim.field) == catalog_key(&fact.claim.field) && claim.value != fact.claim.value)
                        .map(Claim::description)
                        .chain(record.properties.iter().filter(|(field, value)|
                            catalog_key(field) == catalog_key(&fact.claim.field) && **value != fact.claim.value)
                            .map(|(field, value)| format!("{field} — {value}"))))
                    .take(3).collect();
                json!({"key":fact.key,"kind":"fact","subject":title(&fact.record_key),
                    "field":fact.claim.field,"value":fact.claim.value,"status":fact.claim.status,
                    "attributed_to":fact.claim.attributed_to,"time":fact.claim.time,
                    "earlier_values":known_values,"evidence":review_evidence(&fact.claim.evidence, passages)})
            })
            .chain(draft.packet.records.iter().filter(|entry| cards.contains(&entry.key)).map(|entry| {
                let participants: Vec<_> = event_participants.get(&entry.key).into_iter().flatten()
                    .filter_map(|id| title(known.get(id).map_or(id.as_str(), |(key, _)| key))).collect();
                json!({"key":entry.key,"title":entry.title,"kind":entry.kind,
                    "summary":entry.summary,"participants":participants,"properties":entry.properties,
                    "aliases":entry.aliases,
                    "evidence":review_evidence(&entry.evidence, passages),
                    "time":entry.time_label,"year":entry.year,"chapter":entry.chapter,
                    "relative":entry.relative.as_ref().map(|anchor| json!({"event":title(&anchor.key),"order":anchor.order}))})
            }))
            .chain(draft.packet.relations.iter().enumerate().filter_map(|(index, entry)| {
                let key = AnalysisDraft::relation_key(index);
                new_edges.contains(&key).then(|| json!({"key":key,"kind":"relation","from":title(&entry.from),
                    "to":title(&entry.to),"label":entry.label,"directed":entry.directed,
                    "start":entry.start.as_deref().and_then(title),"end":entry.end.as_deref().and_then(title),
                    "end_unknown":entry.end_unknown,"participation_candidate":index >= first + timeline_edges,
                    "evidence":review_evidence(std::slice::from_ref(&entry.evidence), passages)}))
            }))
            .chain(draft.packet.tags[tag_start..].iter().map(|tag| json!({
                "key":tag.key,"kind":"tag","subject":title(&tag.record_key),"name":tag.name,
                "evidence":review_evidence(std::slice::from_ref(&tag.evidence), passages),
            }))).collect();
        for batch in candidates.chunks(review_batch) {
            if review_batch == usize::MAX {
                for candidate in batch.iter().filter(|candidate| requires_review(candidate)) {
                    if let Some(key) = candidate["key"].as_str() {
                        draft.rejected.insert(key.into());
                    }
                }
                continue;
            }
            let mut input = base.clone();
            input["candidates"] = json!(batch);
            let output = match run(PromptStage::Review, &input) {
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
            let mut repairs = Vec::new();
            for candidate in batch {
                let key = candidate["key"].as_str().unwrap_or_default();
                let checked = decision_for(&output, key);
                let decision = checked.and_then(|entry| entry["decision"].as_str());
                if decision == Some("reject")
                    || (requires_review(candidate) && !verified(candidate, checked, passages))
                {
                    draft.rejected.insert(key.into());
                }
                if matches!(decision, Some("needs_review" | "reject")) {
                    if let Some(revision) = checked.and_then(|decision| {
                        Revision::proposed(candidate, decision, passages, &draft)
                    }) {
                        repairs.push(revision);
                    }
                }
            }
            if !repairs.is_empty() {
                input["focus"] = json!("check_revisions");
                input["candidates"] =
                    json!(repairs.iter().map(|(_, item)| item).collect::<Vec<_>>());
                match run(PromptStage::Review, &input) {
                    Ok(output) => {
                        for (revision, candidate) in repairs {
                            let key = candidate["key"].as_str().unwrap_or_default();
                            if verified(&candidate, decision_for(&output, key), passages) {
                                revision.apply(&mut draft);
                                draft.rejected.remove(key);
                                draft.review.insert(
                                    key.into(),
                                    "Предложение исправлено после повторной сверки цитаты.".into(),
                                );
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
                if !values.is_empty() {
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
    if (!part.continues_scene && target.len() < 3) || last.text.chars().count() < 20 {
        return None;
    }
    let tail = target[target.len() - (target.len() / 4).clamp(1, 4)].paragraph;
    let covered = array(timeline, "events")
        .ok()
        .into_iter()
        .flatten()
        .any(|event| {
            quotes(event, &part.passages)
                .any(|proof| (tail..=last.paragraph).contains(&proof.paragraph))
        });
    (!covered).then_some((tail, last.paragraph))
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
    outcome: std::ops::RangeInclusive<u32>,
) {
    let Some(events) = timeline["events"].as_array_mut() else {
        return;
    };
    for event in array(recovery, "events")
        .ok()
        .into_iter()
        .flatten()
        .filter(|event| quotes(event, passages).any(|proof| outcome.contains(&proof.paragraph)))
        .take(2)
    {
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
        events.push(addition);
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

fn decision_for<'a>(output: &'a Value, key: &str) -> Option<&'a Value> {
    let mut decisions = output
        .get("decisions")?
        .as_array()?
        .iter()
        .filter(|decision| decision["key"] == key);
    decisions.next().filter(|_| decisions.next().is_none())
}

fn verified(candidate: &Value, decision: Option<&Value>, passages: &[Passage<'_>]) -> bool {
    decision.is_some_and(|entry| {
        entry["decision"] == "accept"
            && stated_fact_issue(candidate, passages).is_none()
            && quotes(entry, passages).any(|proof| {
                quotes(candidate, passages).any(|original| original.paragraph == proof.paragraph)
            })
    })
}

fn stated_fact_issue(item: &Value, passages: &[Passage<'_>]) -> Option<&'static str> {
    if item["kind"] != "fact" || item["status"] != "stated" {
        return None;
    }
    if quotes(item, passages).any(|excerpt| {
        excerpt.quote.contains('?')
            || catalog_key(&excerpt.quote)
                .split(|character: char| !character.is_alphabetic())
                .any(|word| {
                    matches!(
                        word,
                        "наверное"
                            | "вероятно"
                            | "возможно"
                            | "probably"
                            | "perhaps"
                            | "maybe"
                    )
                })
    }) {
        return Some("Проверьте степень достоверности. В цитате есть вопрос или предположение");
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
    if draft
        .packet
        .references
        .iter()
        .all(|reference| reference.key != entry.key)
    {
        draft
            .packet
            .references
            .push(project_reference(entry, &entry.key, proof));
    }
}

fn already_known_claim(draft: &AnalysisDraft, cards: &[&ProjectCard<'_>], key: &str, claim: &Claim) -> bool {
    let same = |old: &Claim| {
        catalog_key(&old.field) == catalog_key(&claim.field)
            && catalog_key(&old.value) == catalog_key(&claim.value)
            && old.status == claim.status
            && old.attributed_to.as_deref().map(catalog_key) == claim.attributed_to.as_deref().map(catalog_key)
            && old.time.as_deref().map(catalog_key) == claim.time.as_deref().map(catalog_key)
    };
    draft.packet.facts.iter().any(|fact| fact.record_key == key && same(&fact.claim))
        || cards.iter().find(|card| card.key == key)
            .is_some_and(|card| card.record.facts.iter().any(|fact| same(&fact.claim)))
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
        let Some(next) = records
            .iter()
            .find(|entry| entry.key == anchor)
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

fn schema(stage: PromptStage) -> Value {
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
                &[],
            );
            let event = object(
                json!({"key":string,"existing_id":nullable,"clarification":nullable,"title":string,"summary":string,"participants":list(string.clone(), 8),
                "time":time,"status":status,"attributed_to":nullable,"evidence":evidence,"tags":tags}),
                &["key", "title", "summary", "time", "evidence"],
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
                "relation_revision":revision,
                "fact_revision":object(
                    json!({"value":string,"status":status,"attributed_to":nullable,"time":nullable}),
                    &["value","status"],
                )}),
                &["key", "decision", "reason", "evidence"],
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
    fn revisits_the_selected_chapter_and_appends_corrections_to_the_same_source() {
        let temp = tempfile::tempdir().unwrap();
        let archive = crate::storage::Archive::new(temp.path().to_owned()).unwrap();
        let project = archive.create("Liren".into(), String::new(), false).unwrap();
        let body = "Глава первая. Ворота\nМира ждала у ворот.\n\nГлава вторая. Весть\nМира Вейл сообщила, что гонец, возможно, исчез.\nОна узнала о гонце от Тарена.";
        let proof = json!({"paragraph":4,"quote":"Мира Вейл сообщила, что гонец, возможно, исчез."});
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
        let source = archive.apply_reviewed_analysis(&project.id, "Том".into(), body.into(), old).unwrap();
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
        let selected = draft.selected(&HashSet::from(["fact-1".into(), "fact-2".into()])).unwrap();
        let applied = archive.append_reviewed_analysis_to_source(
            &project.id, &source.source_id, body.into(), selected,
        ).unwrap();
        assert_eq!(applied.source_id, source.source_id);
        let updated = archive.world(&project.id).unwrap();
        assert_eq!(updated.sources.len(), 1);
        assert_eq!(updated.records.len(), 2);
        assert_eq!(updated.records.iter().map(|record| record.facts.len()).sum::<usize>(), 3);
        assert!(updated.records.iter().flat_map(|record| &record.facts).all(|fact| fact.claim.evidence[0].paragraph == 4));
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
    fn uses_twelve_kib_fragments_from_40k_context() {
        for (context, repetitions, expected_parts) in [
            (32 * 1024, 512, 2),
            (40 * 1024, 512, 1),
            (40 * 1024, 700, 2),
            (64 * 1024, 700, 2),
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
    fn allows_larger_fragments_only_for_quick_api_analysis() {
        let body = "Картограф ".repeat(800);
        for (context, preset, parts) in [
            (None, AnalysisPreset::Quick, 1),
            (None, AnalysisPreset::Balanced, 2),
            (Some(65536), AnalysisPreset::Quick, 2),
        ] {
            let mut observed = 0;
            analyze_with_options(
                &body,
                &PromptOverrides::default(),
                context,
                None,
                AnalysisLanguage::Source,
                AnalysisOptions { preset, fragment_kib: Some(24) },
                |stage, _, _, _, _, _| match stage {
                    PromptStage::Catalog => {
                        observed += 1;
                        Ok(json!({"cards":[]}))
                    }
                    PromptStage::Chronology => Ok(json!({"events":[],"relations":[]})),
                    PromptStage::Review => unreachable!(),
                },
            ).unwrap();
            assert_eq!(observed, parts);
        }
    }

    #[test]
    fn presets_control_the_number_and_size_of_review_requests() {
        let body = "Iona is a courier in Lanmere.";
        for (preset, expected_batches) in [
            (AnalysisPreset::Quick, vec![]),
            (AnalysisPreset::Balanced, vec![6]),
            (AnalysisPreset::Detailed, vec![4, 2]),
        ] {
            let mut batches = Vec::new();
            analyze_with_options(
                body,
                &PromptOverrides::default(),
                None,
                None,
                AnalysisLanguage::English,
                AnalysisOptions { preset, ..AnalysisOptions::default() },
                |stage, _, input, _, _, _| match stage {
                    PromptStage::Catalog => {
                        let facts: Vec<_> = (1..=5).map(|id| json!({
                            "field": format!("Field {id}"), "value":"Courier", "status":"stated",
                            "evidence":[{"source_id":"source","paragraph":1,"quote":body}]
                        })).collect();
                        Ok(json!({"cards":[{"kind":"character","title":"Iona","aliases":[],"facts":facts}]}))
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
            "Внутри лежали слитки свинца с маркировкой.\n",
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
                            "time":{},"evidence":[quote(4,"лежали слитки свинца")]},
                        {"key":"neighbor","title":"Встреча","summary":"Проводник ждал снаружи.",
                            "time":{},"evidence":[quote(6,"Снаружи ждал проводник.")]}
                    ],"relations":[]})
                }
                PromptStage::Chronology if input["scene"] == 1 => json!({
                    "events":[{"key":"event","title":"Подход","summary":"Дина подошла к двери.","time":{},
                        "evidence":[quote(2,"Дина подошла к двери.")]}],"relations":[]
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
        assert_eq!(titles, ["Подход", "Найдены слитки"]);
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
