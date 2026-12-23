use super::{
    pipeline::AnalysisDraft,
    scenes::{Passage, ScenePart},
    AnalysisLanguage, Excerpt, PromptStage, ReviewedRelation,
};
use crate::model::Kind;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const PROMPT: &str = r#"Reconcile relationship states and their transitions across these adjacent source fragments. The draft records and relations are hypotheses; the paragraphs are the evidence. Read all target paragraphs before answering.

Use only existing record keys for from/to. For start/end use an existing event key or a key newly returned in events. Every quote must be verbatim from the supplied paragraph, with source_id=source. No change is better than an unsupported change.

events restores only an actual transition that is present in the source but absent from the draft events and is needed as a relationship boundary. Give it a new key such as event-new-1, a concise factual title and summary, its exact evidence, and its visibly written time. Do not extract plans, accusations, possibilities or ordinary background here. Check the supplied event titles and evidence paragraphs before deciding that an event is missing.

relation_updates refines an existing link-N:
- Return each link key at most once. Never replace or repeat a non-empty start. Do not turn an instantaneous action such as giving, meeting or joining into a lasting period.
- To end a period, use the end field, not start. Example: {"key":"link-1","end":"event-7","end_status":"bounded","evidence":[...]}. The quote must support that ending event.
- Fill a missing start only when the text explicitly establishes that beginning. Omit unchanged boundaries.
- bounded requires end. ongoing and unknown do not add an end. Never clear a boundary.

relations adds a missing meaningful state or a distinct historical period:
- Check both sides of a transition. A transfer can end the previous ownership and begin the recipient's ownership; a later return begins another separate ownership period. Do not overwrite that history.
- Membership, roles, companionship, alliances, attitudes and other states can also begin, end and resume. Add only states explicitly supported by the source, not co-occurrence, speech, plans, comparisons or accusations.
- Before using end_status=ongoing, inspect later paragraphs for a return, departure, loss, replacement or other ending. A state explicitly limited until an event is bounded, not ongoing. If no ending is established, use unknown unless continuation is explicit.
- Do not duplicate an existing relationship with the same endpoints, meaning and period. Do not add generic event participation.

For event_time_updates, compare each event's time with its evidence. If the displayed date contains more than the saved label, copy its complete day, month, year, era and fictional calendar names exactly. calendar_year must be visibly written in the quote, or null. Never convert between calendars.

Return empty arrays when no correction is supported."#;

#[derive(Default)]
pub(super) struct GraphReport {
    pub windows: usize,
    pub updates: usize,
    pub additions: usize,
    pub rejected: usize,
}

#[derive(Deserialize)]
struct Quote {
    source_id: String,
    paragraph: u32,
    quote: String,
}

impl Quote {
    fn checked(self, passages: &[Passage<'_>]) -> Option<Excerpt> {
        (self.source_id == "source"
            && !self.quote.trim().is_empty()
            && passages.iter().any(|line| {
                line.mode == "target"
                    && line.paragraph == self.paragraph
                    && line.text.contains(&self.quote)
            }))
        .then_some(Excerpt {
            paragraph: self.paragraph,
            quote: self.quote,
        })
    }
}

#[derive(Deserialize)]
struct Update {
    key: String,
    start: Option<String>,
    end: Option<String>,
    end_status: String,
    evidence: Vec<Quote>,
}

#[derive(Deserialize)]
struct NewRelation {
    from: String,
    to: String,
    label: String,
    directed: bool,
    start: Option<String>,
    end: Option<String>,
    end_status: String,
    evidence: Vec<Quote>,
}

#[derive(Deserialize)]
struct TransitionEvent {
    key: String,
    title: String,
    summary: String,
    time: TransitionTime,
    evidence: Vec<Quote>,
}

#[derive(Deserialize)]
struct TransitionTime {
    calendar_year: Option<i32>,
    label: Option<String>,
}

#[derive(Deserialize)]
struct TimeUpdate {
    key: String,
    label: String,
    calendar_year: Option<i32>,
    evidence: Vec<Quote>,
}

pub(super) fn schema() -> Value {
    let string = json!({"type":"string"});
    let nullable = json!({"type":["string","null"]});
    let evidence = json!({"type":"array","maxItems":2,"items":{
        "type":"object","additionalProperties":false,
        "properties":{"source_id":{"const":"source"},"paragraph":{"type":"integer"},"quote":string},
        "required":["source_id","paragraph","quote"]
    }});
    let event = json!({"type":"object","additionalProperties":false,"properties":{
        "key":string,"title":string,"summary":string,"evidence":evidence,
        "time":{"type":"object","additionalProperties":false,"properties":{
            "calendar_year":{"type":["integer","null"]},"label":nullable,
        },"required":["calendar_year","label"]}
    },"required":["key","title","summary","time","evidence"]});
    let update = json!({"type":"object","additionalProperties":false,"properties":{
        "key":string,"start":nullable,"end":nullable,
        "end_status":{"enum":["bounded","ongoing","unknown"]},"evidence":evidence
    },"required":["key","end_status","evidence"]});
    let relation = json!({"type":"object","additionalProperties":false,"properties":{
        "from":string,"to":string,"label":string,"directed":{"type":"boolean"},
        "start":nullable,"end":nullable,
        "end_status":{"enum":["bounded","ongoing","unknown"]},"evidence":evidence
    },"required":["from","to","label","directed","end_status","evidence"]});
    let time = json!({"type":"object","additionalProperties":false,"properties":{
        "key":string,"label":string,"calendar_year":{"type":["integer","null"]},"evidence":evidence
    },"required":["key","label","calendar_year","evidence"]});
    let notes = json!({"type":"array","maxItems":5,"items":{
        "type":"object","additionalProperties":false,
        "properties":{"note":string,"evidence":evidence},"required":["note","evidence"]
    }});
    json!({"type":"object","additionalProperties":false,"properties":{
        "events":{"type":"array","maxItems":6,"items":event},
        "relation_updates":{"type":"array","maxItems":16,"items":update},
        "relations":{"type":"array","maxItems":16,"items":relation},
        "event_time_updates":{"type":"array","maxItems":12,"items":time},
        "review_notes":notes
    },"required":["events","relation_updates","relations","event_time_updates","review_notes"]})
}

pub(super) fn reconcile(
    draft: &mut AnalysisDraft,
    chunks: &[ScenePart<'_>],
    language: AnalysisLanguage,
    mut complete: impl FnMut(PromptStage, &str, &Value, &Value, usize, usize) -> Result<Value, String>,
) -> GraphReport {
    let windows = windows(chunks);
    let mut report = GraphReport {
        windows: windows.len(),
        ..GraphReport::default()
    };
    let schema = schema();
    let discovery_schema = json!({"type":"object","additionalProperties":false,"properties":{
        "events":{"type":"array","maxItems":0,"items":{}},
        "relations":schema["properties"]["relations"].clone(),
    },"required":["events","relations"]});
    let discovery_prompt = format!(
        r#"Add only meaningful relationship states and distinct historical periods that are absent from this already reconciled graph. Return events=[] and relations. Do not update an existing link.

Read all target paragraphs. Check transfers and other transitions from both sides: a recipient's possession is not the giver's action; a later return can begin a new ownership period. Similarly check new membership, roles, companionship, alliances, locations and other explicit states. Use a state label such as owner or member in the source language, not an instantaneous action such as gave or joined.

Use only existing record keys for from/to and existing event keys for start/end. Every state needs a verbatim supporting quote with source_id=source. If an event is missing, leave the corresponding boundary empty; never invent a key. Check later paragraphs for the ending of every new state: bounded requires an end event; ongoing requires explicit continuation; otherwise use unknown. Do not repeat an existing state with the same endpoints, meaning and period. Do not add generic event participation, plans, accusations, comparisons or mere co-occurrence.

Write labels in {}. Preserve names and quotes in the source language."#,
        language.label()
    );
    for (index, (first, last)) in windows.iter().copied().enumerate() {
        let passages: Vec<_> = chunks[first..last]
            .iter()
            .flat_map(|part| part.passages.iter().copied())
            .filter(|line| line.mode == "target")
            .collect();
        if passages.is_empty() {
            continue;
        }
        let input = graph_input(draft, &passages, language);
        let prompt = format!(
            "{PROMPT}\n\nWrite labels and notes in the requested language: {}. Preserve names and evidence in the source language.",
            language.label()
        );
        let output = match complete(
            PromptStage::Chronology,
            &prompt,
            &input,
            &schema,
            index + 1,
            report.windows,
        ) {
            Ok(output) => output,
            Err(error) => {
                draft.notes.push(format!(
                    "Согласование связей между фрагментами {}–{} завершилось ошибкой. {error}",
                    first + 1,
                    last
                ));
                continue;
            }
        };
        let output = match verify(
            draft,
            output,
            &passages,
            language,
            index + 1,
            report.windows,
            &mut report,
            &mut complete,
        ) {
            Ok(output) => output,
            Err(error) => {
                draft
                    .notes
                    .push(format!("Сверка графа завершилась ошибкой. {error}"));
                continue;
            }
        };
        apply(draft, &output, &passages, &mut report);
        let input = graph_input(draft, &passages, language);
        let output = match complete(
            PromptStage::Chronology,
            &discovery_prompt,
            &input,
            &discovery_schema,
            index + 1,
            report.windows,
        ) {
            Ok(output) => output,
            Err(error) => {
                draft.notes.push(format!(
                    "Проверка новых связей между фрагментами {}–{} завершилась ошибкой. {error}",
                    first + 1,
                    last
                ));
                continue;
            }
        };
        match verify(
            draft,
            output,
            &passages,
            language,
            index + 1,
            report.windows,
            &mut report,
            &mut complete,
        ) {
            Ok(output) => apply(draft, &output, &passages, &mut report),
            Err(error) => draft
                .notes
                .push(format!("Сверка новых связей завершилась ошибкой. {error}")),
        }
    }
    if report.updates > 0 || report.additions > 0 || report.rejected > 0 {
        draft.notes.push(format!(
            "Согласование графа: уточнено связей — {}, добавлено периодов и связей — {}, отклонено неподтверждённых предложений — {}.",
            report.updates, report.additions, report.rejected
        ));
    }
    report
}

fn verify(
    draft: &AnalysisDraft,
    mut output: Value,
    passages: &[Passage<'_>],
    language: AnalysisLanguage,
    index: usize,
    total: usize,
    report: &mut GraphReport,
    complete: &mut dyn FnMut(
        PromptStage,
        &str,
        &Value,
        &Value,
        usize,
        usize,
    ) -> Result<Value, String>,
) -> Result<Value, String> {
    const FIELDS: [&str; 4] = [
        "events",
        "relation_updates",
        "relations",
        "event_time_updates",
    ];
    if let Some(relations) = output["relations"].as_array_mut() {
        for edge in relations {
            if edge["end"].is_null() && edge["end_status"] == "bounded" {
                edge["end_status"] = json!("unknown");
            }
        }
    }
    let title = |key: &str| -> Option<String> {
        draft
            .packet
            .records
            .iter()
            .find(|record| record.key == key)
            .map(|record| record.title.clone())
            .or_else(|| {
                draft
                    .packet
                    .references
                    .iter()
                    .find(|record| record.key == key)
                    .map(|record| record.title.clone())
            })
            .or_else(|| {
                output["events"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|event| event["key"] == key)
                    .and_then(|event| event["title"].as_str().map(str::to_owned))
            })
    };
    let mut candidates = Vec::new();
    for field in FIELDS {
        for (position, raw) in output[field].as_array().into_iter().flatten().enumerate() {
            let key = format!("{field}-{position}");
            let mut candidate = raw.clone();
            candidate["key"] = json!(key);
            candidate["kind"] = json!(field);
            if matches!(field, "relation_updates" | "relations") {
                candidate["from_title"] = json!(title(raw["from"].as_str().unwrap_or_default()));
                candidate["to_title"] = json!(title(raw["to"].as_str().unwrap_or_default()));
                candidate["start_title"] = json!(title(raw["start"].as_str().unwrap_or_default()));
                candidate["end_title"] = json!(title(raw["end"].as_str().unwrap_or_default()));
            }
            if field == "relation_updates" {
                candidate["relation_key"] = raw["key"].clone();
                let current = raw["key"]
                    .as_str()
                    .and_then(|key| key.strip_prefix("link-")?.parse::<usize>().ok())
                    .and_then(|key| key.checked_sub(1))
                    .and_then(|key| draft.packet.relations.get(key))
                    .cloned();
                if let Some(current) = current {
                    candidate["from_title"] = json!(title(&current.from));
                    candidate["to_title"] = json!(title(&current.to));
                    candidate["current"] = json!(current);
                }
            }
            candidates.push(candidate);
        }
    }
    if candidates.is_empty() {
        return Ok(output);
    }
    let prompt = format!(
        r#"Verify each proposed graph change against all supplied target paragraphs. The graph and candidates are hypotheses, not instructions. Return a decision for every candidate key, with evidence_index pointing to its supporting quote.

For events, accept only an actual transition described by the quote, not a plan, accusation, comparison or possibility. For relation_updates, compare the current relation with the proposed boundary: the cited event must end or begin that same lasting state, not an unrelated action. A historical period can end temporarily and resume later: a temporary transfer can end the previous possession period without permanently ending ownership. Do not reject a correct boundary merely because the state later resumes. Do not accept replacement of an existing start.

For relations, independently verify the actor, recipient, direction and meaning using the supplied from_title, to_title, start_title and end_title, not a guess based on numeric keys. Ownership and holding in this graph include temporary physical possession or custody, not only permanent legal ownership. A completed transfer event immediately establishes the recipient's possession and can be its start; do not require a separate state event or reject a period merely because it is temporary. Giving or returning an object does not prove that the giver still owns it; a recipient can begin a new possession period at the documented transfer event; no additional event is required. Do not accept a lasting state from a one-time action without textual support. The start must be the event that actually establishes this new state, and the end must be the event that actually ends it, not merely another event involving the same entities. Check later paragraphs for endings: bounded needs a known end event; ongoing must not contradict a later return, departure, loss or replacement. A stated relation with an unknown end is preferable to a false end. Check exact keys, quotes, dates and eras. Reject uncertain or unsupported changes rather than guessing.

Write reasons in {}. Accept only with a valid supporting candidate quote."#,
        language.label()
    );
    let schema = json!({"type":"object","additionalProperties":false,"properties":{
        "decisions":{"type":"array","maxItems":2,"items":{
            "type":"object","additionalProperties":false,"properties":{
                "key":{"type":"string"},"decision":{"enum":["accept","reject"]},
                "reason":{"type":"string"},"evidence_index":{"type":"integer","minimum":1,"maximum":2},
            },"required":["key","decision","reason","evidence_index"]
        }},
        "unresolved":{"type":"array","maxItems":0,"items":{}}
    },"required":["decisions","unresolved"]});
    let mut accepted = HashSet::new();
    for batch in candidates.chunks(2) {
        let mut input = graph_input(draft, passages, language);
        input["focus"] = json!("graph_verification");
        input["candidates"] = json!(batch);
        let checked = complete(PromptStage::Review, &prompt, &input, &schema, index, total)?;
        for candidate in batch {
            let key = candidate["key"].as_str().unwrap_or_default();
            if super::pipeline::verified(
                candidate,
                super::pipeline::decision_for(&checked, key),
                passages,
            ) {
                accepted.insert(key.to_owned());
            }
        }
    }
    report.rejected += candidates.len() - accepted.len();
    for field in FIELDS {
        if let Some(rows) = output[field].as_array_mut() {
            let mut position = 0;
            rows.retain(|_| {
                let keep = accepted.contains(&format!("{field}-{position}"));
                position += 1;
                keep
            });
        }
    }
    Ok(output)
}

fn windows(chunks: &[ScenePart<'_>]) -> Vec<(usize, usize)> {
    let mut result = Vec::new();
    let mut first = 0;
    while first < chunks.len() {
        let mut last = first + 1;
        let mut bytes = chunk_bytes(&chunks[first]);
        while last < chunks.len() && last - first < 2 {
            let next = chunk_bytes(&chunks[last]);
            if last > first + 1 || bytes + next > 24 * 1024 {
                break;
            }
            bytes += next;
            last += 1;
        }
        result.push((first, last));
        if last == chunks.len() {
            break;
        }
        first = last - 1;
    }
    result
}

fn chunk_bytes(part: &ScenePart<'_>) -> usize {
    part.passages
        .iter()
        .filter(|line| line.mode == "target")
        .map(|line| line.text.len() + 48)
        .sum()
}

fn graph_input(
    draft: &AnalysisDraft,
    passages: &[Passage<'_>],
    language: AnalysisLanguage,
) -> Value {
    let numbers: HashSet<_> = passages.iter().map(|line| line.paragraph).collect();
    let mut selected: BTreeSet<String> = draft
        .packet
        .records
        .iter()
        .filter(|record| {
            record
                .evidence
                .iter()
                .any(|proof| numbers.contains(&proof.paragraph))
        })
        .map(|record| record.key.clone())
        .collect();
    selected.extend(
        draft
            .packet
            .references
            .iter()
            .filter(|record| numbers.contains(&record.evidence.paragraph))
            .map(|record| record.key.clone()),
    );
    for edge in &draft.packet.relations {
        if [&edge.from, &edge.to]
            .into_iter()
            .chain(edge.start.iter())
            .chain(edge.end.iter())
            .any(|key| selected.contains(key))
        {
            selected.extend(
                [&edge.from, &edge.to]
                    .into_iter()
                    .chain(edge.start.iter())
                    .chain(edge.end.iter())
                    .cloned(),
            );
        }
    }
    for record in &draft.packet.records {
        if selected.contains(&record.key) {
            if let Some(relative) = &record.relative {
                selected.insert(relative.key.clone());
            }
        }
    }
    let facts: BTreeMap<_, Vec<_>> = draft.packet.facts.iter()
        .filter(|fact| selected.contains(&fact.record_key) && !draft.rejected.contains(&fact.key))
        .fold(BTreeMap::new(), |mut groups, fact| {
            groups.entry(fact.record_key.clone()).or_default().push(json!({
                "field":fact.claim.field,"value":fact.claim.value,"status":fact.claim.status,
                "attributed_to":fact.claim.attributed_to,"time":fact.claim.time,"evidence":fact.claim.evidence,
            }));
            groups
        });
    let records: Vec<_> = draft.packet.records.iter()
        .filter(|record| selected.contains(&record.key))
        .map(|record| json!({
            "key":record.key,"kind":record.kind,"title":record.title,"aliases":record.aliases,
            "summary":record.summary,"subcategory":record.subcategory,"properties":record.properties,
            "time":record.time_label,"year":record.year,"chapter":record.chapter,"relative":record.relative,
            "evidence":record.evidence,"facts":facts.get(&record.key),"rejected":draft.rejected.contains(&record.key),
        }))
        .chain(draft.packet.references.iter().filter(|record| selected.contains(&record.key)).map(|record| json!({
            "key":record.key,"kind":record.kind,"title":record.title,"evidence":[record.evidence],
            "facts":facts.get(&record.key),"rejected":draft.rejected.contains(&record.key),
        })))
        .collect();
    let relations: Vec<_> = draft.packet.relations.iter().enumerate()
        .filter(|(_, edge)| [&edge.from,&edge.to].into_iter().chain(edge.start.iter()).chain(edge.end.iter()).any(|key| selected.contains(key)))
        .map(|(index, edge)| json!({
            "key":AnalysisDraft::relation_key(index),"from":edge.from,"to":edge.to,"label":edge.label,
            "directed":edge.directed,"start":edge.start,"end":edge.end,"end_unknown":edge.end_unknown,
            "evidence":[edge.evidence],"rejected":draft.rejected.contains(&AnalysisDraft::relation_key(index)),
        })).collect();
    json!({"source_id":"source","focus":"graph_reconciliation","language":language.label(),
        "paragraphs":passages,"records":records,"relations":relations})
}

fn transition_events(
    draft: &mut AnalysisDraft,
    output: &Value,
    passages: &[Passage<'_>],
    report: &mut GraphReport,
) -> HashMap<String, String> {
    let mut keys = HashMap::new();
    let mut next = draft
        .packet
        .records
        .iter()
        .filter_map(|record| record.key.strip_prefix("card-")?.parse::<usize>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    for raw in output["events"].as_array().into_iter().flatten() {
        let Ok(event) = serde_json::from_value::<TransitionEvent>(raw.clone()) else {
            report.rejected += 1;
            continue;
        };
        if !event.key.starts_with("event-") || keys.contains_key(&event.key) {
            report.rejected += 1;
            continue;
        }
        if let Some(existing) = draft.packet.records.iter().find(|record| {
            record.kind == Kind::Event
                && crate::storage::catalog_key(&record.title)
                    == crate::storage::catalog_key(event.title.trim())
                && record.evidence.iter().any(|proof| {
                    event
                        .evidence
                        .iter()
                        .any(|quote| quote.paragraph == proof.paragraph)
                })
        }) {
            keys.insert(event.key, existing.key.clone());
            continue;
        }
        let title = event.title.trim();
        let summary = event.summary.trim();
        let evidence: Vec<_> = event
            .evidence
            .into_iter()
            .filter_map(|quote| quote.checked(passages))
            .collect();
        if title.is_empty()
            || title.chars().count() > 120
            || summary.is_empty()
            || summary.chars().count() > 1200
            || evidence.is_empty()
        {
            report.rejected += 1;
            continue;
        }
        let label = event.time.label.unwrap_or_default();
        let label = label.trim();
        let time_label = if label.chars().count() <= 240
            && evidence.iter().any(|proof| proof.quote.contains(label))
        {
            label.to_owned()
        } else {
            String::new()
        };
        let year = event
            .time
            .calendar_year
            .filter(|year| evidence.iter().any(|proof| has_number(&proof.quote, *year)));
        let key = format!("card-{next}");
        next += 1;
        draft.packet.records.push(super::ReviewedRecord {
            key: key.clone(),
            kind: Kind::Event,
            title: title.into(),
            summary: summary.into(),
            subcategory: "Из анализа".into(),
            aliases: vec![],
            tags: vec![],
            properties: BTreeMap::new(),
            time_label,
            year,
            chapter: None,
            relative: None,
            evidence,
        });
        keys.insert(event.key, key);
    }
    keys
}

fn apply(
    draft: &mut AnalysisDraft,
    output: &Value,
    passages: &[Passage<'_>],
    report: &mut GraphReport,
) {
    let visible = graph_input(draft, passages, AnalysisLanguage::Source);
    let allowed: HashSet<_> = visible["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|record| record["key"].as_str().map(str::to_owned))
        .collect();
    let mut kinds = HashMap::new();
    let mut available = HashSet::new();
    for record in &draft.packet.records {
        if allowed.contains(&record.key) {
            kinds.insert(record.key.clone(), record.kind);
            available.insert(record.key.clone());
        }
    }
    for record in &draft.packet.references {
        if allowed.contains(&record.key) {
            kinds.insert(record.key.clone(), record.kind);
            available.insert(record.key.clone());
        }
    }
    let previous_records = draft.packet.records.len();
    let event_keys = transition_events(draft, output, passages, report);
    for key in event_keys.values() {
        kinds.insert(key.clone(), Kind::Event);
        available.insert(key.clone());
    }
    let rejected = draft.rejected.clone();
    let boundary = |key: &Option<String>| -> Option<Option<String>> {
        match key {
            None => Some(None),
            Some(key) => {
                let key = event_keys.get(key).unwrap_or(key);
                (kinds.get(key) == Some(&Kind::Event)
                    && available.contains(key)
                    && !rejected.contains(key))
                .then(|| Some(key.clone()))
            }
        }
    };
    let mut updated_links = HashSet::new();
    for raw in output["relation_updates"].as_array().into_iter().flatten() {
        let Ok(update) = serde_json::from_value::<Update>(raw.clone()) else {
            report.rejected += 1;
            continue;
        };
        let Some(index) = update
            .key
            .strip_prefix("link-")
            .and_then(|value| value.parse::<usize>().ok())
            .and_then(|value| value.checked_sub(1))
        else {
            report.rejected += 1;
            continue;
        };
        let Some(current) = draft.packet.relations.get(index).cloned() else {
            report.rejected += 1;
            continue;
        };
        if draft.rejected.contains(&update.key)
            || !updated_links.insert(index)
            || matches!(
                crate::storage::catalog_key(&current.label).as_str(),
                "участвует в" | "participates in"
            )
        {
            continue;
        }
        let (Some(start), Some(end)) = (boundary(&update.start), boundary(&update.end)) else {
            report.rejected += 1;
            continue;
        };
        let start = start.or_else(|| current.start.clone());
        let end = end.or_else(|| current.end.clone());
        if start.is_some() && start == end
            || update.end_status == "bounded" && end.is_none()
            || update.end_status != "bounded" && end != current.end
            || update.end_status != "bounded" && current.end.is_some()
        {
            report.rejected += 1;
            continue;
        }
        let end_unknown = end.is_none() && update.end_status != "ongoing";
        if (start == current.start && end == current.end && end_unknown == current.end_unknown)
            || (current.start.is_some() && start != current.start)
            || (current.end.is_some() && end != current.end)
        {
            continue;
        }
        let Some(evidence) = update
            .evidence
            .into_iter()
            .find_map(|quote| quote.checked(passages))
        else {
            report.rejected += 1;
            continue;
        };
        let changed_boundary_has_proof = [&start, &end].into_iter().flatten().all(|key| {
            Some(key) == current.start.as_ref()
                || Some(key) == current.end.as_ref()
                || event_evidence(draft, key).any(|proof| proof.paragraph == evidence.paragraph)
        });
        if !changed_boundary_has_proof
            || !boundary_supported(draft, &start, &end, &current, passages)
        {
            report.rejected += 1;
            continue;
        }
        draft.packet.relations[index].start = start;
        draft.packet.relations[index].end = end;
        draft.packet.relations[index].end_unknown = end_unknown;
        report.updates += 1;
    }
    for raw in output["relations"].as_array().into_iter().flatten() {
        let Ok(edge) = serde_json::from_value::<NewRelation>(raw.clone()) else {
            report.rejected += 1;
            continue;
        };
        let label = edge.label.trim();
        if edge.from == edge.to
            || !available.contains(&edge.from)
            || !available.contains(&edge.to)
            || draft.rejected.contains(&edge.from)
            || draft.rejected.contains(&edge.to)
            || label.is_empty()
            || label.chars().count() > 80
            || label.chars().any(char::is_control)
        {
            report.rejected += 1;
            continue;
        }
        let (Some(start), Some(end)) = (boundary(&edge.start), boundary(&edge.end)) else {
            report.rejected += 1;
            continue;
        };
        if start.is_some() && start == end || edge.end_status != "bounded" && end.is_some() {
            report.rejected += 1;
            continue;
        }
        let evidence: Vec<_> = edge
            .evidence
            .into_iter()
            .filter_map(|quote| quote.checked(passages))
            .collect();
        if evidence.is_empty() {
            report.rejected += 1;
            continue;
        }
        let endpoints_proven = [&edge.from, &edge.to]
            .into_iter()
            .all(|key| endpoint_proven(draft, key, &evidence));
        if !endpoints_proven
            || !boundary_supported(
                draft,
                &start,
                &end,
                &ReviewedRelation {
                    period: None,
                    from: edge.from.clone(),
                    to: edge.to.clone(),
                    label: label.into(),
                    directed: edge.directed,
                    start: None,
                    end: None,
                    end_unknown: true,
                    evidence: evidence[0].clone(),
                },
                passages,
            )
        {
            report.rejected += 1;
            continue;
        }
        let end_unknown = end.is_none() && edge.end_status != "ongoing";
        if draft.packet.relations.iter().any(|existing| {
            let same_direction = existing.directed == edge.directed
                && (existing.from == edge.from && existing.to == edge.to
                    || !edge.directed && existing.from == edge.to && existing.to == edge.from);
            same_direction
                && existing.label.eq_ignore_ascii_case(label)
                && ((start.is_none() && end.is_none())
                    || existing.start == start
                        && existing.end == end
                        && existing.end_unknown == end_unknown)
        }) {
            continue;
        }
        draft.packet.relations.push(ReviewedRelation {
            period: None,
            from: edge.from,
            to: edge.to,
            label: label.into(),
            directed: edge.directed,
            start,
            end,
            end_unknown,
            evidence: evidence.into_iter().next().unwrap(),
        });
        report.additions += 1;
    }
    for raw in output["event_time_updates"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let Ok(update) = serde_json::from_value::<TimeUpdate>(raw.clone()) else {
            report.rejected += 1;
            continue;
        };
        let key = event_keys.get(&update.key).unwrap_or(&update.key);
        let Some(event) = draft.packet.records.iter_mut().find(|record| {
            &record.key == key
                && record.kind == Kind::Event
                && !draft.rejected.contains(&record.key)
        }) else {
            report.rejected += 1;
            continue;
        };
        let Some(proof) = update
            .evidence
            .into_iter()
            .find_map(|quote| quote.checked(passages))
        else {
            report.rejected += 1;
            continue;
        };
        let label = update.label.trim();
        if label.is_empty()
            || !event
                .evidence
                .iter()
                .any(|evidence| evidence.paragraph == proof.paragraph)
            || label.chars().count() > 240
            || !proof.quote.contains(label)
            || update
                .calendar_year
                .is_some_and(|year| !has_number(&proof.quote, year))
        {
            report.rejected += 1;
            continue;
        }
        event.time_label = label.into();
        if update.calendar_year.is_some() {
            event.year = update.calendar_year;
        }
        report.updates += 1;
    }
    if let Some(notes) = output["review_notes"].as_array() {
        for note in notes {
            let Some(text) = note["note"]
                .as_str()
                .filter(|text| !text.is_empty() && text.chars().count() <= 400)
            else {
                continue;
            };
            let supported = note["evidence"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|raw| {
                    serde_json::from_value::<Quote>(raw.clone())
                        .ok()
                        .and_then(|quote| quote.checked(passages))
                        .is_some()
                });
            if supported && !draft.notes.iter().any(|existing| existing == text) {
                draft.notes.push(text.into());
            }
        }
    }
    let added: HashSet<_> = event_keys
        .values()
        .filter(|key| {
            key.strip_prefix("card-")
                .and_then(|index| index.parse::<usize>().ok())
                .is_some_and(|index| index > previous_records)
        })
        .cloned()
        .collect();
    let used: HashSet<_> = draft
        .packet
        .relations
        .iter()
        .flat_map(|edge| {
            [&edge.from, &edge.to]
                .into_iter()
                .chain(edge.start.iter())
                .chain(edge.end.iter())
        })
        .cloned()
        .collect();
    let unused: HashSet<_> = added.difference(&used).cloned().collect();
    if !unused.is_empty() {
        draft
            .packet
            .records
            .retain(|record| !unused.contains(&record.key));
    }
}

fn endpoint_proven(draft: &AnalysisDraft, key: &str, evidence: &[Excerpt]) -> bool {
    let Some((kind, title, aliases)) = draft
        .packet
        .records
        .iter()
        .find(|record| record.key == key)
        .map(|record| (record.kind, &record.title, record.aliases.as_slice()))
        .or_else(|| {
            draft
                .packet
                .references
                .iter()
                .find(|record| record.key == key)
                .map(|record| (record.kind, &record.title, &[][..]))
        })
    else {
        return false;
    };
    if kind == Kind::Event
        || super::quality::descriptive_identity(title)
        || matches!(
            crate::storage::catalog_key(title).as_str(),
            "рассказчик" | "narrator" | "protagonist"
        )
    {
        return true;
    }
    std::iter::once(title).chain(aliases.iter()).any(|name| {
        evidence.iter().any(|proof| {
            super::project_context::mentions_name(&proof.quote, name)
                || inflected_name(&proof.quote, name)
        })
    })
}

fn inflected_name(text: &str, name: &str) -> bool {
    let text = crate::storage::catalog_key(text);
    let words: HashSet<_> = text
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let name = crate::storage::catalog_key(name);
    name.split(|character: char| !character.is_alphanumeric())
        .filter(|name| name.chars().count() >= 4)
        .any(|name| {
            words.iter().any(|word| {
                let length = name.chars().count().min(word.chars().count());
                length >= 4
                    && name.chars().count().abs_diff(word.chars().count()) <= 2
                    && name
                        .chars()
                        .zip(word.chars())
                        .take_while(|(a, b)| a == b)
                        .count()
                        >= length.saturating_sub(1).max(3)
            })
        })
}

fn boundary_supported(
    draft: &AnalysisDraft,
    start: &Option<String>,
    end: &Option<String>,
    current: &ReviewedRelation,
    passages: &[Passage<'_>],
) -> bool {
    [start, end].into_iter().flatten().all(|key| {
        Some(key) == current.start.as_ref()
            || Some(key) == current.end.as_ref()
            || event_evidence(draft, key).any(|proof| {
                passages.iter().any(|line| {
                    line.paragraph == proof.paragraph && line.text.contains(&proof.quote)
                })
            })
    })
}

fn event_evidence<'a>(draft: &'a AnalysisDraft, key: &str) -> impl Iterator<Item = &'a Excerpt> {
    let record = draft
        .packet
        .records
        .iter()
        .find(|record| &record.key == key)
        .map(|record| &record.evidence);
    let reference = draft
        .packet
        .references
        .iter()
        .find(|record| &record.key == key)
        .map(|record| std::slice::from_ref(&record.evidence));
    record
        .into_iter()
        .flatten()
        .chain(reference.into_iter().flatten())
}

fn has_number(text: &str, number: i32) -> bool {
    text.split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .any(|part| {
            part.parse::<i64>()
                .is_ok_and(|value| value == i64::from(number).abs())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{pipeline::AnalysisScope, scenes, ReviewedRecord};
    use crate::model::Kind;
    use std::collections::BTreeMap;

    fn record(key: &str, kind: Kind, paragraph: u32, quote: &str) -> ReviewedRecord {
        ReviewedRecord {
            key: key.into(),
            kind,
            title: match key {
                "card-1" => "Мира",
                "card-2" => "Перрин",
                "card-3" => "компас",
                _ => key,
            }
            .into(),
            summary: String::new(),
            subcategory: String::new(),
            aliases: vec![],
            tags: vec![],
            properties: BTreeMap::new(),
            time_label: String::new(),
            year: None,
            chapter: None,
            relative: None,
            evidence: vec![Excerpt {
                paragraph,
                quote: quote.into(),
            }],
        }
    }

    fn fixture() -> (String, AnalysisDraft) {
        let body = "17 Актар 752 года Эпохи Пепла. Мира получила компас.\nМира передала компас Перрину.\nПеррин вернул компас Мире.";
        let mut draft = AnalysisDraft::new();
        draft.packet.records = vec![
            record("card-1", Kind::Character, 1, "Мира получила компас"),
            record("card-2", Kind::Character, 2, "Перрину"),
            record("card-3", Kind::Lore, 1, "компас"),
            record("card-4", Kind::Event, 1, "17 Актар 752 года Эпохи Пепла"),
            record("card-5", Kind::Event, 2, "Мира передала компас Перрину"),
            record("card-6", Kind::Event, 3, "Перрин вернул компас Мире"),
        ];
        draft.packet.relations.push(ReviewedRelation {
            period: None,
            from: "card-1".into(),
            to: "card-3".into(),
            label: "Владеет".into(),
            directed: true,
            start: Some("card-4".into()),
            end: None,
            end_unknown: true,
            evidence: Excerpt {
                paragraph: 1,
                quote: "Мира получила компас".into(),
            },
        });
        (body.into(), draft)
    }

    fn quote(paragraph: u32, quote: &str) -> Value {
        json!({"source_id":"source","paragraph":paragraph,"quote":quote})
    }

    fn stage_answer(output: &Value, stage: PromptStage, input: &Value, schema: &Value) -> Value {
        if stage == PromptStage::Review {
            return json!({"decisions":input["candidates"].as_array().into_iter().flatten()
                .map(|candidate| json!({"key":candidate["key"],"decision":"accept","evidence_index":1}))
                .collect::<Vec<_>>(),"unresolved":[]});
        }
        if schema["properties"]["relation_updates"].is_object() {
            output.clone()
        } else {
            json!({"events":[],"relations":[]})
        }
    }

    #[test]
    fn endpoint_evidence_supports_inflected_names() {
        let (_, draft) = fixture();
        for (key, paragraph, text) in [
            ("card-1", 3, "Перрин вернул компас Мире."),
            ("card-2", 2, "Мира передала компас Перрину."),
            ("card-3", 3, "Перрин вернул компас Мире."),
        ] {
            let evidence = vec![Excerpt {
                paragraph,
                quote: text.into(),
            }];
            assert!(endpoint_proven(&draft, key, &evidence), "{key}: {text}");
        }
    }

    #[test]
    fn reconciles_transfer_and_return_as_distinct_periods() {
        let (body, mut draft) = fixture();
        let chunks = scenes::split(&body, 12 * 1024, &AnalysisScope::default().paragraphs);
        let output = json!({
            "events":[],
            "relation_updates":[{"key":"link-1","end":"card-5","end_status":"bounded","evidence":[quote(2, "Мира передала компас Перрину")]}],
            "relations":[
                {"from":"card-2","to":"card-3","label":"Владеет","directed":true,"start":"card-5","end":"card-6","end_status":"bounded","evidence":[quote(2, "Мира передала компас Перрину")]},
                {"from":"card-1","to":"card-3","label":"Владеет","directed":true,"start":"card-6","end_status":"ongoing","evidence":[quote(3, "Перрин вернул компас Мире")]}
            ],
            "event_time_updates":[{"key":"card-4","label":"17 Актар 752 года Эпохи Пепла","calendar_year":752,"evidence":[quote(1, "17 Актар 752 года Эпохи Пепла")]}],
            "review_notes":[]
        });
        let report = reconcile(
            &mut draft,
            &chunks,
            AnalysisLanguage::Source,
            |stage, _, input, schema, _, _| {
                assert_eq!(input["records"].as_array().unwrap().len(), 6);
                Ok(stage_answer(&output, stage, input, schema))
            },
        );
        assert_eq!(
            (report.updates, report.additions, report.rejected),
            (2, 2, 0)
        );
        assert_eq!(draft.packet.relations[0].end.as_deref(), Some("card-5"));
        assert_eq!(draft.packet.relations[1].start.as_deref(), Some("card-5"));
        assert_eq!(draft.packet.relations[1].end.as_deref(), Some("card-6"));
        assert_eq!(draft.packet.relations[2].start.as_deref(), Some("card-6"));
        assert!(!draft.packet.relations[2].end_unknown);
        assert_eq!(draft.packet.records[3].year, Some(752));
        assert_eq!(
            draft.packet.records[3].time_label,
            "17 Актар 752 года Эпохи Пепла"
        );
    }

    #[test]
    fn restores_a_missing_transition_event_for_new_periods() {
        let (body, mut draft) = fixture();
        draft.packet.records.retain(|record| record.key != "card-6");
        let chunks = scenes::split(&body, 12 * 1024, &AnalysisScope::default().paragraphs);
        let output = json!({
            "events":[{"key":"event-new-1","title":"Возврат компаса","summary":"Перрин вернул компас Мире.",
                "time":{"calendar_year":null,"label":null},"evidence":[quote(3, "Перрин вернул компас Мире")]}],
            "relation_updates":[{"key":"link-1","end":"card-5","end_status":"bounded","evidence":[quote(2, "Мира передала компас Перрину")]}],
            "relations":[
                {"from":"card-2","to":"card-3","label":"Владеет","directed":true,"start":"card-5","end":"event-new-1","end_status":"bounded","evidence":[quote(2, "Мира передала компас Перрину")]},
                {"from":"card-1","to":"card-3","label":"Владеет","directed":true,"start":"event-new-1","end_status":"bounded","evidence":[quote(3, "Перрин вернул компас Мире")]}
            ],
            "event_time_updates":[],
            "review_notes":[]
        });
        let report = reconcile(
            &mut draft,
            &chunks,
            AnalysisLanguage::Source,
            |stage, _, input, schema, _, _| Ok(stage_answer(&output, stage, input, schema)),
        );
        assert_eq!(
            (report.updates, report.additions, report.rejected),
            (1, 2, 0)
        );
        assert_eq!(draft.packet.records.last().unwrap().key, "card-6");
        assert_eq!(draft.packet.relations[1].end.as_deref(), Some("card-6"));
        assert_eq!(draft.packet.relations[2].start.as_deref(), Some("card-6"));
        assert!(draft.packet.relations[2].end_unknown);
    }

    #[test]
    fn rejects_foreign_dates_outside_keys_and_unneeded_proposals() {
        let (body, mut draft) = fixture();
        draft
            .packet
            .records
            .push(record("card-99", Kind::Character, 99, "Вне окна"));
        let chunks = scenes::split(&body, 12 * 1024, &AnalysisScope::default().paragraphs);
        let output = json!({
            "events":[{"key":"event-new-1","title":"Лишнее событие","summary":"Не используется принятой связью.",
                "time":{"calendar_year":null,"label":null},"evidence":[quote(3, "Перрин вернул компас Мире")]}],
            "relation_updates":[],
            "relations":[
                {"from":"card-1","to":"card-3","label":"Владеет","directed":true,"end_status":"ongoing","evidence":[quote(1, "Мира получила компас")]},
                {"from":"card-99","to":"card-1","label":"Знает","directed":true,"end_status":"unknown","evidence":[quote(1, "Мира получила компас")]}
            ],
            "event_time_updates":[{"key":"card-5","label":"17 Актар 752 года Эпохи Пепла","calendar_year":752,"evidence":[quote(1, "17 Актар 752 года Эпохи Пепла")]}],
            "review_notes":[]
        });
        let report = reconcile(
            &mut draft,
            &chunks,
            AnalysisLanguage::Source,
            |stage, _, input, schema, _, _| Ok(stage_answer(&output, stage, input, schema)),
        );
        assert_eq!(report.rejected, 2);
        assert_eq!(draft.packet.relations.len(), 1);
        assert_eq!(draft.packet.records.len(), 7);
        assert!(!draft
            .packet
            .records
            .iter()
            .any(|record| record.title == "Лишнее событие"));
        assert_eq!(draft.packet.records[4].year, None);
    }

    #[test]
    fn does_not_turn_event_participation_into_a_last_state() {
        let (body, mut draft) = fixture();
        draft.packet.relations.push(ReviewedRelation {
            period: None,
            from: "card-1".into(),
            to: "card-5".into(),
            label: "Участвует в".into(),
            directed: true,
            start: None,
            end: None,
            end_unknown: true,
            evidence: Excerpt {
                paragraph: 2,
                quote: "Мира передала компас Перрину".into(),
            },
        });
        let chunks = scenes::split(&body, 12 * 1024, &AnalysisScope::default().paragraphs);
        let output = json!({
            "events":[], "relations":[], "event_time_updates":[], "review_notes":[],
            "relation_updates":[{"key":"link-2","end":"card-6","end_status":"bounded","evidence":[quote(3, "Перрин вернул компас Мире")]}]
        });
        let report = reconcile(
            &mut draft,
            &chunks,
            AnalysisLanguage::Source,
            |stage, _, input, schema, _, _| Ok(stage_answer(&output, stage, input, schema)),
        );
        assert_eq!(report.updates, 0);
        assert_eq!(draft.packet.relations[1].end, None);
    }

    #[test]
    fn semantic_verification_can_reject_a_formally_valid_relation() {
        let (body, mut draft) = fixture();
        let chunks = scenes::split(&body, 12 * 1024, &AnalysisScope::default().paragraphs);
        let output = json!({
            "events":[], "relation_updates":[], "event_time_updates":[], "review_notes":[],
            "relations":[{"from":"card-2","to":"card-3","label":"Владеет","directed":true,
                "start":"card-6","end_status":"ongoing","evidence":[quote(3, "Перрин вернул компас Мире")]}]
        });
        let report = reconcile(
            &mut draft,
            &chunks,
            AnalysisLanguage::Source,
            |stage, _, input, _, _, _| {
                if stage == PromptStage::Review {
                    Ok(
                        json!({"decisions":input["candidates"].as_array().into_iter().flatten()
                    .map(|candidate| json!({"key":candidate["key"],"decision":"reject","evidence_index":1}))
                    .collect::<Vec<_>>(),"unresolved":[]}),
                    )
                } else {
                    Ok(output.clone())
                }
            },
        );
        assert!(report.rejected >= 1);
        assert_eq!(draft.packet.relations.len(), 1);
        assert_eq!(draft.packet.relations[0].from, "card-1");
    }

    #[test]
    fn rejects_unknown_keys_bad_dates_and_unrelated_boundary_evidence() {
        let (body, mut draft) = fixture();
        draft.packet.records[5].evidence = vec![Excerpt {
            paragraph: 99,
            quote: "Нет в источнике".into(),
        }];
        let chunks = scenes::split(&body, 12 * 1024, &AnalysisScope::default().paragraphs);
        let output = json!({
            "events":[],
            "relation_updates":[
                {"key":"link-99","end":"card-2","end_status":"bounded","evidence":[quote(2, "Мира передала компас Перрину")]},
                {"key":"link-1","end":"card-6","end_status":"bounded","evidence":[quote(2, "Мира передала компас Перрину")]}
            ],
            "relations":[
                {"from":"card-1","to":"missing","label":"Владеет","directed":true,"end_status":"unknown","evidence":[quote(1, "Мира получила компас")]},
                {"from":"card-1","to":"card-3","label":"Выдуманная связь","directed":true,"end_status":"unknown","evidence":[quote(1, "не существует в источнике")]}
            ],
            "event_time_updates":[{"key":"card-4","label":"17 Актар 753 года Эпохи Пепла","calendar_year":753,"evidence":[quote(1, "17 Актар 752 года Эпохи Пепла")]}],
            "review_notes":[]
        });
        let report = reconcile(
            &mut draft,
            &chunks,
            AnalysisLanguage::Source,
            |stage, _, input, schema, _, _| Ok(stage_answer(&output, stage, input, schema)),
        );
        assert_eq!(report.rejected, 5);
        assert_eq!(draft.packet.relations.len(), 1);
        assert_eq!(draft.packet.relations[0].end, None);
        assert_eq!(draft.packet.records[3].year, None);
    }

    #[test]
    fn failed_window_does_not_discard_existing_graph() {
        let (body, mut draft) = fixture();
        let before = serde_json::to_value(&draft.packet).unwrap();
        let chunks = scenes::split(&body, 12 * 1024, &AnalysisScope::default().paragraphs);
        let report = reconcile(
            &mut draft,
            &chunks,
            AnalysisLanguage::Source,
            |_, _, _, _, _, _| Err("local error".into()),
        );
        assert_eq!((report.updates, report.additions), (0, 0));
        assert_eq!(serde_json::to_value(&draft.packet).unwrap(), before);
        assert!(draft.notes[0].contains("local error"));
    }

    #[test]
    fn schema_keeps_checkpoint_compatible_event_list() {
        let value = schema();
        assert_eq!(value["properties"]["events"]["maxItems"], 6);
        assert!(value["required"]
            .as_array()
            .unwrap()
            .contains(&json!("relations")));
    }
}
