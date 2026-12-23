use super::pipeline::AnalysisPreset;
use crate::{
    model::{EvidenceLocation, Kind, Record, Relation, RelativeOrder, Timing, World},
    storage::catalog_key,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaintenanceKind {
    Duplicate,
    Relation,
    Chronology,
}

impl MaintenanceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Duplicate => "Дедупликация",
            Self::Relation => "Связи",
            Self::Chronology => "Хронология",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaintenanceAction {
    MergeRecords { keep: Record, duplicate: Record },
    AddRelation { relation: Relation },
    RemoveRelation { relation: Relation },
    UpdateRelation { before: Relation, after: Relation },
    UpdateTiming { record: Record, timing: Timing },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MaintenanceItem {
    pub key: String,
    pub kind: MaintenanceKind,
    pub title: String,
    pub detail: String,
    pub action: Option<MaintenanceAction>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MaintenanceReport {
    pub items: Vec<MaintenanceItem>,
    pub records: usize,
    pub relations: usize,
}

impl MaintenanceReport {
    pub fn actionable(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.action.is_some())
            .count()
    }

    fn push(
        &mut self,
        kind: MaintenanceKind,
        title: String,
        detail: String,
        action: Option<MaintenanceAction>,
    ) {
        self.items.push(MaintenanceItem {
            key: format!("maintenance-{}", self.items.len() + 1),
            kind,
            title,
            detail,
            action,
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaintenanceOptions {
    pub duplicates: bool,
    pub relations: bool,
    pub chronology: bool,
    pub preset: AnalysisPreset,
}

impl Default for MaintenanceOptions {
    fn default() -> Self {
        Self {
            duplicates: true,
            relations: true,
            chronology: true,
            preset: AnalysisPreset::Balanced,
        }
    }
}

impl MaintenanceOptions {
    pub fn enabled(self) -> bool {
        self.duplicates || self.relations || self.chronology
    }
}

pub fn analyze(world: &World, options: MaintenanceOptions) -> MaintenanceReport {
    let mut report = MaintenanceReport {
        records: world
            .records
            .iter()
            .filter(|record| !record.archived)
            .count(),
        relations: world.relations.len(),
        ..Default::default()
    };
    if options.duplicates {
        duplicates(world, options.preset, &mut report);
    }
    if options.relations {
        relations(world, options.preset, &mut report);
    }
    if options.chronology {
        chronology(world, options.preset, &mut report);
    }
    report
}

fn duplicates(world: &World, preset: AnalysisPreset, report: &mut MaintenanceReport) {
    let records: Vec<_> = world
        .records
        .iter()
        .filter(|record| !record.archived)
        .collect();
    let mut pairs = BTreeSet::new();
    let mut exact = BTreeMap::<(String, String), Vec<usize>>::new();
    let mut neighborhoods = BTreeMap::<(String, String), Vec<usize>>::new();
    for (index, record) in records.iter().enumerate() {
        let names: Vec<_> = std::iter::once(&record.title)
            .chain(
                (preset != AnalysisPreset::Quick)
                    .then_some(&record.aliases)
                    .into_iter()
                    .flatten(),
            )
            .collect();
        for name in names {
            let key = name_key(name);
            if key.is_empty() {
                continue;
            }
            exact
                .entry((record.kind.as_str().into(), key))
                .or_default()
                .push(index);
            if preset == AnalysisPreset::Detailed {
                let compact = compact_name(name);
                let chars: Vec<_> = compact.chars().collect();
                if chars.len() >= 6 {
                    neighborhoods
                        .entry((record.kind.as_str().into(), compact.clone()))
                        .or_default()
                        .push(index);
                    for removed in 0..chars.len() {
                        let key: String = chars
                            .iter()
                            .enumerate()
                            .filter_map(|(position, character)| {
                                (position != removed).then_some(character)
                            })
                            .collect();
                        neighborhoods
                            .entry((record.kind.as_str().into(), key))
                            .or_default()
                            .push(index);
                    }
                }
            }
        }
    }
    for (_, indices) in exact.into_iter().chain(neighborhoods) {
        for (position, &left) in indices.iter().enumerate() {
            for &right in &indices[position + 1..] {
                if left != right {
                    pairs.insert((left.min(right), left.max(right)));
                }
            }
        }
    }
    if preset == AnalysisPreset::Detailed {
        for (left, first) in records.iter().enumerate() {
            for (right, second) in records.iter().enumerate().skip(left + 1) {
                if matches!(
                    first.kind,
                    Kind::Character | Kind::Organization | Kind::Lore
                ) && first.kind == second.kind
                    && prefix_names(first, second)
                {
                    pairs.insert((left, right));
                }
            }
        }
    }
    let mut review_pairs = BTreeSet::new();
    pairs.retain(
        |&(left, right)| match duplicate_verdict(records[left], records[right], preset) {
            Some(DuplicateVerdict::Merge) => true,
            Some(DuplicateVerdict::Review(_)) => {
                review_pairs.insert((left, right));
                false
            }
            None => false,
        },
    );

    let mut parents: Vec<usize> = (0..records.len()).collect();
    for &(left, right) in &pairs {
        union(&mut parents, left, right);
    }
    let mut groups = BTreeMap::<usize, Vec<usize>>::new();
    for index in 0..records.len() {
        let root = root(&mut parents, index);
        groups.entry(root).or_default().push(index);
    }
    let related: HashMap<&str, usize> = world
        .relations
        .iter()
        .flat_map(|edge| {
            [
                (edge.source_id.as_str(), 1_usize),
                (edge.target_id.as_str(), 1),
            ]
        })
        .fold(HashMap::new(), |mut counts, (id, count)| {
            *counts.entry(id).or_default() += count;
            counts
        });
    for (_, mut group) in groups.into_iter().filter(|(_, group)| group.len() > 1) {
        group.sort_by(|&left, &right| {
            let score = |record: &Record| -> usize {
                record.facts.len() * 4
                    + related.get(record.id.as_str()).copied().unwrap_or_default() * 3
                    + record.aliases.len() * 2
                    + record.properties.len()
                    + usize::from(!record.summary.trim().is_empty())
            };
            score(records[right])
                .cmp(&score(records[left]))
                .then_with(|| records[left].id.cmp(&records[right].id))
        });
        let keep = records[group[0]];
        for &index in &group[1..] {
            let duplicate = records[index];
            let Some(verdict) = duplicate_verdict(keep, duplicate, preset) else {
                continue;
            };
            let title = format!("{} ← {}", keep.title, duplicate.title);
            match verdict {
                DuplicateVerdict::Merge => report.push(
                    MaintenanceKind::Duplicate,
                    title,
                    format!(
                        "Основная карточка: «{}». «{}» будет архивирована, а не удалена. Псевдонимы, теги и незаполненные свойства будут объединены, связи перенесены.",
                        keep.title, duplicate.title
                    ),
                    Some(MaintenanceAction::MergeRecords {
                        keep: keep.clone(),
                        duplicate: duplicate.clone(),
                    }),
                ),
                DuplicateVerdict::Review(reason) => report.push(
                    MaintenanceKind::Duplicate,
                    title,
                    format!(
                        "Нужна ручная проверка тождества: {reason}. Карточки не будут объединены автоматически."
                    ),
                    None,
                ),
            }
        }
    }
    for (left, right) in review_pairs {
        let Some(DuplicateVerdict::Review(reason)) =
            duplicate_verdict(records[left], records[right], preset)
        else {
            continue;
        };
        report.push(
            MaintenanceKind::Duplicate,
            format!("{} ← {}", records[left].title, records[right].title),
            format!(
                "Нужна ручная проверка тождества: {reason}. Карточки не будут объединены автоматически."
            ),
            None,
        );
    }
}

enum DuplicateVerdict {
    Merge,
    Review(&'static str),
}

fn duplicate_verdict(
    left: &Record,
    right: &Record,
    preset: AnalysisPreset,
) -> Option<DuplicateVerdict> {
    if left.kind != right.kind {
        return None;
    }
    if collective_title(left) || collective_title(right) {
        return (name_key(&left.title) == name_key(&right.title))
            .then_some(DuplicateVerdict::Merge);
    }
    if left.kind == Kind::Event {
        return (name_key(&left.title) == name_key(&right.title))
            .then_some(DuplicateVerdict::Merge);
    }
    let aliases = preset != AnalysisPreset::Quick;
    let left_names = names(left, aliases);
    let right_names = names(right, aliases);
    let exact = left_names
        .iter()
        .any(|name| right_names.iter().any(|other| name == other));
    let detailed = preset == AnalysisPreset::Detailed
        && matches!(left.kind, Kind::Character | Kind::Organization | Kind::Lore);
    let fuzzy = detailed && similar_names(left, right);
    let prefix = detailed && prefix_names(left, right);
    if !(exact || fuzzy || prefix) || different_identity_numbers(left, right) {
        return None;
    }
    if invariant_fact_conflict(left, right) {
        return Some(DuplicateVerdict::Review(
            "подтверждённые составы или материалы различаются без указания разных периодов",
        ));
    }
    if exact || fuzzy {
        return Some(DuplicateVerdict::Merge);
    }
    if shared_fact_and_excerpt(left, right) {
        return Some(DuplicateVerdict::Merge);
    }
    if shared_field(left, right) || shared_excerpt(left, right) {
        return Some(DuplicateVerdict::Review(
            "похожее начало имени поддержано только косвенным совпадением",
        ));
    }
    None
}

fn prefix_names(left: &Record, right: &Record) -> bool {
    let left = names(left, true);
    let right = names(right, true);
    left.iter().any(|first| {
        right.iter().any(|second| {
            let (short, long) = if first.chars().count() < second.chars().count() {
                (first, second)
            } else {
                (second, first)
            };
            short.chars().count() >= 3
                && short != long
                && long
                    .strip_prefix(short.as_str())
                    .is_some_and(|rest| rest.chars().next().is_some_and(char::is_alphabetic))
        })
    })
}

#[derive(PartialEq, Eq)]
enum IdentityNumber {
    Arabic(String),
    Roman(i32),
}

fn identity_number(name: &str) -> Option<IdentityNumber> {
    let stem = name.split(['§', '¶']).next().unwrap_or(name);
    let stem = name_key(stem);
    let mut words = stem.split_whitespace();
    let last = words.next_back()?;
    if words.next().is_none() {
        return None;
    }
    if last.chars().all(|character| character.is_ascii_digit()) {
        let number = last.trim_start_matches('0');
        return Some(IdentityNumber::Arabic(if number.is_empty() {
            "0".into()
        } else {
            number.into()
        }));
    }
    if last.chars().count() > 8 {
        return None;
    }
    let mut total = 0;
    let mut previous = 0;
    for character in last.chars().rev() {
        let value = match character {
            'i' => 1,
            'v' => 5,
            'x' => 10,
            'l' => 50,
            'c' => 100,
            _ => return None,
        };
        if value < previous {
            total -= value;
        } else {
            total += value;
            previous = value;
        }
    }
    Some(IdentityNumber::Roman(total))
}

fn different_identity_numbers(left: &Record, right: &Record) -> bool {
    let mut matching_number = false;
    let mut missing_number = false;
    for first in names(left, true) {
        for second in names(right, true) {
            let first_compact = compact_name(&first);
            let second_compact = compact_name(&second);
            let related = first == second
                || (first_compact
                    .chars()
                    .count()
                    .max(second_compact.chars().count())
                    >= 6
                    && within_one_edit(&first_compact, &second_compact))
                || (first_compact.chars().count() >= 3
                    && second_compact.starts_with(&first_compact))
                || (second_compact.chars().count() >= 3
                    && first_compact.starts_with(&second_compact));
            if !related {
                continue;
            }
            match (identity_number(&first), identity_number(&second)) {
                (Some(first), Some(second)) if first != second => return true,
                (Some(_), Some(_)) => matching_number = true,
                (Some(_), None) | (None, Some(_))
                    if !first.contains(['§', '¶']) && !second.contains(['§', '¶']) =>
                {
                    missing_number = true;
                }
                _ => {}
            }
        }
    }
    missing_number && !matching_number
}

pub(super) fn invariant_claim_conflict(left: &super::Claim, right: &super::Claim) -> bool {
    let field = name_key(&left.field);
    matches!(
        field.as_str(),
        "состав" | "материал" | "ингредиенты" | "composition" | "material" | "ingredients"
    ) && left.status == super::ClaimStatus::Stated
        && right.status == super::ClaimStatus::Stated
        && left
            .time
            .as_deref()
            .is_none_or(|time| time.trim().is_empty())
        && right
            .time
            .as_deref()
            .is_none_or(|time| time.trim().is_empty())
        && !name_key(&left.value).is_empty()
        && name_key(&left.value) != name_key(&right.value)
}

fn invariant_fact_conflict(left: &Record, right: &Record) -> bool {
    left.facts.iter().any(|first| {
        right
            .facts
            .iter()
            .any(|second| invariant_claim_conflict(&first.claim, &second.claim))
    })
}

fn identity_field(field: &str) -> bool {
    !matches!(
        name_key(field).as_str(),
        "" | "category" | "категория" | "type" | "тип" | "вид"
    )
}

fn shared_fact_and_excerpt(left: &Record, right: &Record) -> bool {
    left.facts.iter().any(|first| {
        right.facts.iter().any(|second| {
            first.source_id == second.source_id
                && identity_field(&first.claim.field)
                && name_key(&first.claim.field) == name_key(&second.claim.field)
                && !name_key(&first.claim.value).is_empty()
                && name_key(&first.claim.value) == name_key(&second.claim.value)
                && first.claim.evidence.iter().any(|proof| {
                    second.claim.evidence.iter().any(|other| {
                        proof.paragraph == other.paragraph
                            && !proof.quote.trim().is_empty()
                            && proof.quote.trim() == other.quote.trim()
                    })
                })
        })
    })
}

fn shared_field(left: &Record, right: &Record) -> bool {
    left.facts.iter().any(|first| {
        right.facts.iter().any(|second| {
            identity_field(&first.claim.field)
                && name_key(&first.claim.field) == name_key(&second.claim.field)
        })
    })
}

fn shared_excerpt(left: &Record, right: &Record) -> bool {
    left.facts.iter().any(|first| {
        right.facts.iter().any(|second| {
            first.source_id == second.source_id
                && first.claim.evidence.iter().any(|proof| {
                    second.claim.evidence.iter().any(|other| {
                        proof.paragraph == other.paragraph
                            && !proof.quote.trim().is_empty()
                            && proof.quote.trim() == other.quote.trim()
                    })
                })
        })
    })
}

fn collective_title(record: &Record) -> bool {
    if !matches!(record.kind, Kind::Character | Kind::Organization) {
        return false;
    }
    let folded = catalog_key(&record.title);
    folded.contains(['&', '+', ';'])
        || (record.kind == Kind::Character && folded.contains(','))
        || name_key(&record.title)
            .split_whitespace()
            .any(|word| matches!(word, "и" | "and" | "et" | "und" | "y" | "e"))
}

pub(crate) fn name_key(name: &str) -> String {
    catalog_key(name)
        .chars()
        .map(|character| {
            if character.is_alphanumeric() {
                character
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn names(record: &Record, aliases: bool) -> Vec<String> {
    std::iter::once(&record.title)
        .chain(
            (aliases && !collective_title(record))
                .then_some(&record.aliases)
                .into_iter()
                .flatten(),
        )
        .map(|name| name_key(name.split(['§', '¶']).next().unwrap_or(name)))
        .filter(|name| !name.is_empty())
        .collect()
}

fn compact_name(name: &str) -> String {
    catalog_key(name)
        .chars()
        .filter(|character| character.is_alphanumeric())
        .collect()
}

fn similar_names(left: &Record, right: &Record) -> bool {
    names(left, true).iter().any(|a| {
        names(right, true).iter().any(|b| {
            let a = compact_name(a);
            let b = compact_name(b);
            a.chars().count().min(b.chars().count()) >= 6 && within_one_edit(&a, &b)
        })
    })
}

fn within_one_edit(left: &str, right: &str) -> bool {
    let a: Vec<_> = left.chars().collect();
    let b: Vec<_> = right.chars().collect();
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    if a.len() == b.len() {
        let differences: Vec<_> = (0..a.len()).filter(|&index| a[index] != b[index]).collect();
        return differences.len() == 1
            || (differences.len() == 2
                && differences[0] + 1 == differences[1]
                && a[differences[0]] == b[differences[1]]
                && a[differences[1]] == b[differences[0]]);
    }
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    (0..long.len()).any(|removed| {
        long.iter()
            .enumerate()
            .filter_map(|(index, value)| (index != removed).then_some(value))
            .eq(short.iter())
    })
}

fn root(parents: &mut [usize], index: usize) -> usize {
    let mut current = index;
    while parents[current] != current {
        current = parents[current];
    }
    let mut index = index;
    while parents[index] != current {
        let next = parents[index];
        parents[index] = current;
        index = next;
    }
    current
}

fn union(parents: &mut [usize], left: usize, right: usize) {
    let left = root(parents, left);
    let right = root(parents, right);
    if left != right {
        parents[right] = left;
    }
}

fn event_reaches(events: &HashMap<&str, &Record>, from: &str, target: &str) -> bool {
    if from == target {
        return false;
    }
    let mut edges = HashMap::<&str, Vec<&str>>::new();
    for event in events.values() {
        let (Some(anchor), Some(order)) = (event.timing.anchor_id.as_deref(), event.timing.order)
        else {
            continue;
        };
        let (before, after) = match order {
            RelativeOrder::Before => (event.id.as_str(), anchor),
            RelativeOrder::After => (anchor, event.id.as_str()),
        };
        edges.entry(before).or_default().push(after);
    }
    let mut pending = vec![from];
    let mut seen = HashSet::new();
    while let Some(id) = pending.pop() {
        if id == target {
            return true;
        }
        if seen.insert(id) {
            pending.extend(edges.get(id).into_iter().flatten().copied());
        }
    }
    false
}

fn relations(world: &World, preset: AnalysisPreset, report: &mut MaintenanceReport) {
    let active: HashMap<_, _> = world
        .records
        .iter()
        .filter(|record| !record.archived)
        .map(|record| (record.id.as_str(), record))
        .collect();
    let event_records: HashMap<_, _> = active
        .values()
        .filter(|record| record.kind == Kind::Event)
        .map(|record| (record.id.as_str(), *record))
        .collect();
    let mut signatures = BTreeMap::<String, Vec<&Relation>>::new();
    for relation in &world.relations {
        let (source, target) = if !relation.directed && relation.target_id < relation.source_id {
            (relation.target_id.as_str(), relation.source_id.as_str())
        } else {
            (relation.source_id.as_str(), relation.target_id.as_str())
        };
        let signature = format!(
            "{source}\0{target}\0{}\0{}\0{:?}\0{:?}\0{}",
            name_key(&relation.label),
            relation.directed,
            relation.start_event_id,
            relation.end_event_id,
            relation.end_unknown
        );
        signatures.entry(signature).or_default().push(relation);
        if !active.contains_key(relation.source_id.as_str())
            || !active.contains_key(relation.target_id.as_str())
        {
            report.push(
                MaintenanceKind::Relation,
                format!("Проверить «{}»", relation.label),
                "У связи отсутствует активная карточка на одном из концов.".into(),
                None,
            );
        }
        for (boundary, role) in [
            (relation.start_event_id.as_deref(), "Начало"),
            (relation.end_event_id.as_deref(), "Окончание"),
        ] {
            let Some(id) = boundary else { continue };
            let issue = match active.get(id) {
                None => Some("отсутствует в активной картотеке или архивировано"),
                Some(record) if record.kind != Kind::Event => {
                    Some("указывает на карточку, которая не является событием")
                }
                _ => None,
            };
            if let Some(issue) = issue {
                report.push(
                    MaintenanceKind::Relation,
                    format!("Проверить границу «{}»", relation.label),
                    format!(
                        "{role} связи {issue}. Период нельзя надёжно сопоставить с таймлайном."
                    ),
                    None,
                );
            }
        }
        if relation.end_event_id.is_some() && relation.end_unknown {
            let mut after = relation.clone();
            after.end_unknown = false;
            report.push(
                MaintenanceKind::Relation,
                format!("Исправить статус окончания «{}»", relation.label),
                "Задано событие окончания, поэтому флаг «окончание неизвестно» будет снят. Начало, окончание, направление и смысл связи не изменятся.".into(),
                Some(MaintenanceAction::UpdateRelation { before: relation.clone(), after }),
            );
        }
        if relation.start_event_id.is_some() && relation.start_event_id == relation.end_event_id {
            report.push(
                MaintenanceKind::Relation,
                format!("Проверить период «{}»", relation.label),
                "Начало и окончание связи указывают на одно событие.".into(),
                None,
            );
        }
        if let (Some(start), Some(end)) = (
            relation
                .start_event_id
                .as_deref()
                .and_then(|id| active.get(id)),
            relation
                .end_event_id
                .as_deref()
                .and_then(|id| active.get(id)),
        ) {
            let calendar_conflict = calendar_starts_after(&start.timing, &end.timing);
            let relative_conflict = event_reaches(&event_records, &end.id, &start.id);
            if calendar_conflict || relative_conflict {
                report.push(
                    MaintenanceKind::Relation,
                    format!("Противоречие периода «{}»", relation.label),
                    format!(
                        "Событие начала «{}» датировано или следует позже события окончания «{}».",
                        start.title, end.title
                    ),
                    None,
                );
            }
        }
    }
    for (_, mut group) in signatures.into_iter().filter(|(_, group)| group.len() > 1) {
        group.sort_by(|left, right| left.id.cmp(&right.id));
        for duplicate in &group[1..] {
            report.push(
                MaintenanceKind::Relation,
                format!("Удалить повтор «{}»", duplicate.label),
                "Такая же связь с теми же направлением и временными границами уже есть. Удаляется только выбранный повтор.".into(),
                Some(MaintenanceAction::RemoveRelation { relation: (*duplicate).clone() }),
            );
        }
    }
    if preset == AnalysisPreset::Quick {
        return;
    }

    let records: Vec<_> = active.values().copied().collect();
    let mut mentions = BTreeMap::<(String, u32), BTreeMap<usize, String>>::new();
    for (index, record) in records.iter().enumerate() {
        if let (Some(source), Some(paragraph)) = (&record.source_id, record.source_paragraph) {
            mentions
                .entry((source.clone(), paragraph))
                .or_default()
                .entry(index)
                .or_insert_with(|| record.summary.clone());
        }
        for fact in &record.facts {
            for proof in &fact.claim.evidence {
                mentions
                    .entry((fact.source_id.clone(), proof.paragraph))
                    .or_default()
                    .entry(index)
                    .or_insert_with(|| proof.quote.clone());
            }
        }
    }
    let pair = |left: &str, right: &str| {
        if left <= right {
            (left.to_owned(), right.to_owned())
        } else {
            (right.to_owned(), left.to_owned())
        }
    };
    let existing: HashSet<_> = world
        .relations
        .iter()
        .map(|edge| pair(&edge.source_id, &edge.target_id))
        .collect();
    let mut candidates = BTreeMap::<(usize, usize), Vec<(EvidenceLocation, String)>>::new();
    for ((source, paragraph), cards) in mentions {
        let ids: Vec<_> = cards.keys().copied().collect();
        for (position, left) in ids.iter().enumerate() {
            for &right in &ids[position + 1..] {
                if existing.contains(&pair(&records[*left].id, &records[right].id)) {
                    continue;
                }
                let quote = cards[left].clone();
                candidates.entry((*left, right)).or_default().push((
                    EvidenceLocation {
                        source_id: source.clone(),
                        paragraph,
                    },
                    quote,
                ));
            }
        }
    }
    let threshold = if preset == AnalysisPreset::Detailed {
        1
    } else {
        2
    };
    let limit = if preset == AnalysisPreset::Detailed {
        100
    } else {
        50
    };
    let mut candidates: Vec<_> = candidates
        .into_iter()
        .filter(|(_, proofs)| proofs.len() >= threshold)
        .collect();
    candidates.sort_by(|(left_pair, left_proofs), (right_pair, right_proofs)| {
        right_proofs
            .len()
            .cmp(&left_proofs.len())
            .then_with(|| records[left_pair.0].id.cmp(&records[right_pair.0].id))
            .then_with(|| records[left_pair.1].id.cmp(&records[right_pair.1].id))
    });
    for ((left, right), mut proofs) in candidates.into_iter().take(limit) {
        proofs.sort_by(|(left, _), (right, _)| {
            (&left.source_id, left.paragraph).cmp(&(&right.source_id, right.paragraph))
        });
        let evidence = proofs[0].0.clone();
        let quote = proofs[0].1.trim();
        let source = world
            .sources
            .iter()
            .find(|source| source.id == evidence.source_id)
            .map(|source| source.title.as_str())
            .unwrap_or("источник");
        report.push(
            MaintenanceKind::Relation,
            format!("{} ↔ {}", records[left].title, records[right].title),
            format!(
                "Совместных упоминаний: {}. Предлагается нейтральная связь «Совместное упоминание».\n\n{} · §{} · «{}»",
                proofs.len(), source, evidence.paragraph, quote
            ),
            Some(MaintenanceAction::AddRelation {
                relation: Relation {
                    id: String::new(),
                    source_id: records[left].id.clone(),
                    target_id: records[right].id.clone(),
                    label: "Совместное упоминание".into(),
                    directed: false,
                    start_event_id: None,
                    end_event_id: None,
                    end_unknown: true,
                    evidence: Some(evidence),
                },
            }),
        );
    }
}

fn chronology(world: &World, preset: AnalysisPreset, report: &mut MaintenanceReport) {
    let events: HashMap<_, _> = world
        .records
        .iter()
        .filter(|record| record.kind == Kind::Event && !record.archived)
        .map(|record| (record.id.as_str(), record))
        .collect();
    let mut sorted: Vec<_> = events.values().copied().collect();
    sorted.sort_by(|left, right| left.id.cmp(&right.id));
    let mut states = HashMap::<&str, u8>::new();
    let mut cycles = BTreeSet::new();
    for event in &sorted {
        visit_cycles(event, &events, &mut states, &mut cycles);
    }
    for id in cycles {
        if let Some(event) = events.get(id) {
            report.push(
                MaintenanceKind::Chronology,
                format!("Цикл относительных дат: {}", event.title),
                "Цепочка «до/после» возвращается к этому же событию. Измените одну из опорных дат вручную.".into(),
                None,
            );
        }
    }
    for event in sorted.iter().copied() {
        let timing = &event.timing;
        if timing
            .year
            .zip(timing.end_year)
            .is_some_and(|(start, end)| end < start)
        {
            report.push(
                MaintenanceKind::Chronology,
                format!("Проверить период: {}", event.title),
                "Год окончания меньше года начала.".into(),
                None,
            );
        }
        if timing.anchor_id.is_some() != timing.order.is_some() {
            report.push(
                MaintenanceKind::Chronology,
                format!("Неполная относительная дата: {}", event.title),
                "Нужно указать и опорное событие, и порядок «до» или «после».".into(),
                None,
            );
        }
        if let (Some(anchor_id), Some(order)) = (&timing.anchor_id, timing.order) {
            match events.get(anchor_id.as_str()) {
                None => report.push(
                    MaintenanceKind::Chronology,
                    format!("Нет опорного события: {}", event.title),
                    "Опорное событие отсутствует в активной картотеке.".into(),
                    None,
                ),
                Some(anchor) if !timing.approximate && !anchor.timing.approximate => {
                    let contradiction = match order {
                        RelativeOrder::Before => calendar_starts_after(timing, &anchor.timing),
                        RelativeOrder::After => calendar_starts_after(&anchor.timing, timing),
                    };
                    if contradiction {
                        report.push(
                            MaintenanceKind::Chronology,
                            format!("Дата противоречит порядку: {}", event.title),
                            format!(
                                "Календарные даты не согласуются с порядком «{} » относительно «{}». Проверьте год или опорное событие.",
                                if order == RelativeOrder::Before { "до" } else { "после" }, anchor.title
                            ),
                            None,
                        );
                    }
                }
                _ => {}
            }
        }
        let mut revised = timing.clone();
        let mut inferred_date = false;
        let mut inferred_relative = None;
        if timing.year.is_none()
            && !event
                .properties
                .contains_key(super::pipeline::UNVERIFIED_YEAR)
        {
            if let Some((start, end, approximate)) = parse_years(&timing.label) {
                revised.year = Some(start);
                revised.end_year = end;
                revised.approximate = approximate;
                inferred_date = true;
            }
        }
        if preset != AnalysisPreset::Quick
            && timing.anchor_id.is_none()
            && !timing.label.trim().is_empty()
        {
            if let Some((anchor, order)) = explicit_relative(event, &sorted) {
                revised.anchor_id = Some(anchor.id.clone());
                revised.order = Some(order);
                inferred_relative = Some((anchor, order));
            }
        }
        if inferred_date || inferred_relative.is_some() {
            let mut explanations = Vec::new();
            if inferred_date {
                explanations.push("восстановлена календарная дата".to_owned());
            }
            if let Some((anchor, order)) = inferred_relative {
                explanations.push(format!(
                    "установлен порядок «{}» относительно «{}»",
                    if order == RelativeOrder::Before {
                        "до"
                    } else {
                        "после"
                    },
                    anchor.title
                ));
            }
            report.push(
                MaintenanceKind::Chronology,
                format!("Уточнить время: {}", event.title),
                format!(
                    "Из подписи «{}»: {}. Проверьте эпоху, исходную формулировку и опорное событие перед применением.",
                    timing.label,
                    explanations.join("; ")
                ),
                Some(MaintenanceAction::UpdateTiming { record: event.clone(), timing: revised }),
            );
        } else if preset == AnalysisPreset::Detailed
            && timing.label.trim().is_empty()
            && timing.anchor_id.is_none()
            && timing.chapter.is_some()
            && event.source_id.is_some()
        {
            let previous = sorted
                .iter()
                .filter(|candidate| {
                    candidate.id != event.id
                        && candidate.source_id == event.source_id
                        && candidate.timing.chapter < event.timing.chapter
                })
                .max_by(|left, right| {
                    left.timing
                        .chapter
                        .cmp(&right.timing.chapter)
                        .then_with(|| right.id.cmp(&left.id))
                });
            if let Some(anchor) = previous {
                let mut revised = timing.clone();
                revised.anchor_id = Some(anchor.id.clone());
                revised.order = Some(RelativeOrder::After);
                report.push(
                    MaintenanceKind::Chronology,
                    format!("Сопоставить порядок: {}", event.title),
                    format!("По главам источника событие следует после «{}». Это порядок повествования, а не доказательство хронологии: проверьте возможный флэшбек.", anchor.title),
                    Some(MaintenanceAction::UpdateTiming { record: event.clone(), timing: revised }),
                );
            }
        }
    }
}

fn explicit_relative<'a>(
    event: &Record,
    events: &'a [&'a Record],
) -> Option<(&'a Record, RelativeOrder)> {
    let order = super::temporal::relative_order(&event.timing.label)?;
    let label = format!(" {} ", name_key(&event.timing.label));
    let mut matches = Vec::new();
    for candidate in events
        .iter()
        .copied()
        .filter(|candidate| candidate.id != event.id)
    {
        let matched = std::iter::once(&candidate.title)
            .chain(&candidate.aliases)
            .map(|name| name_key(name))
            .filter(|name| name.chars().count() >= 3 && label.contains(&format!(" {name} ")))
            .map(|name| name.chars().count())
            .max()
            .map(|length| (candidate, length));
        if let Some(matched) = matched {
            matches.push(matched);
        }
    }
    let longest = matches.iter().map(|(_, length)| *length).max()?;
    matches.retain(|(_, length)| *length == longest);
    matches.sort_by(|(left, _), (right, _)| left.id.cmp(&right.id));
    matches.dedup_by(|(left, _), (right, _)| left.id == right.id);
    (matches.len() == 1).then(|| (matches[0].0, order))
}

fn visit_cycles<'a>(
    event: &'a Record,
    events: &HashMap<&'a str, &'a Record>,
    states: &mut HashMap<&'a str, u8>,
    cycles: &mut BTreeSet<&'a str>,
) {
    match states.get(event.id.as_str()).copied().unwrap_or_default() {
        1 => {
            cycles.insert(event.id.as_str());
            return;
        }
        2 => return,
        _ => {}
    }
    states.insert(event.id.as_str(), 1);
    if let Some(anchor) = event
        .timing
        .anchor_id
        .as_deref()
        .and_then(|id| events.get(id))
    {
        visit_cycles(anchor, events, states, cycles);
    }
    states.insert(event.id.as_str(), 2);
}

fn calendar_starts_after(start: &Timing, end: &Timing) -> bool {
    let years_conflict = start
        .year
        .zip(end.end_year.or(end.year))
        .is_some_and(|(start, end)| start > end);
    if years_conflict {
        return true;
    }
    if start.approximate || end.approximate || start.year != end.year {
        return false;
    }
    let exact_day = |timing: &Timing| {
        (timing.end_year.is_none())
            .then(|| super::temporal::calendar_day(&timing.label))
            .flatten()
            .filter(|date| Some(date.0) == timing.year)
    };
    exact_day(start)
        .zip(exact_day(end))
        .is_some_and(|(start, end)| start > end)
}

fn parse_years(label: &str) -> Option<(i32, Option<i32>, bool)> {
    super::temporal::years(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        analysis::{Claim, ClaimStatus, Excerpt, RecordFact},
        model::{Project, SourceInfo},
    };

    fn record(id: &str, kind: Kind, title: &str) -> Record {
        Record {
            id: id.into(),
            kind,
            custom_type_id: None,
            title: title.into(),
            summary: String::new(),
            aliases: Vec::new(),
            tags: Vec::new(),
            subcategory_id: None,
            properties: Default::default(),
            facts: Vec::new(),
            timing: Timing::default(),
            source_id: None,
            source_paragraph: None,
            archived: false,
            updated_at: String::new(),
        }
    }

    fn world(records: Vec<Record>) -> World {
        World {
            project: Project {
                id: "project".into(),
                name: "Project".into(),
                description: String::new(),
                sample: false,
            },
            records,
            relations: Vec::new(),
            sources: Vec::new(),
            subcategories: Vec::new(),
            tags: Vec::new(),
            custom_record_types: Vec::new(),
        }
    }

    fn options(preset: AnalysisPreset) -> MaintenanceOptions {
        MaintenanceOptions {
            preset,
            ..Default::default()
        }
    }

    fn with_fact(
        mut entry: Record,
        field: &str,
        value: &str,
        paragraph: u32,
        quote: &str,
    ) -> Record {
        entry.facts.push(RecordFact {
            source_id: "source".into(),
            claim: Claim {
                questions: vec![],
                period: None,
                field: field.into(),
                value: value.into(),
                status: ClaimStatus::Stated,
                attributed_to: None,
                time: None,
                evidence: vec![Excerpt {
                    paragraph,
                    quote: quote.into(),
                }],
            },
        });
        entry
    }

    #[test]
    fn numbered_entities_are_not_merged_by_fuzzy_name_only() {
        let first = with_fact(
            record("scout-1", Kind::Character, "Разведчик 1"),
            "Роль",
            "Разведчик",
            5015,
            "Целых два разведчика в одном отряде?",
        );
        let second = with_fact(
            record("scout-2", Kind::Character, "Разведчик 2"),
            "Роль",
            "Разведчик",
            5015,
            "Целых два разведчика в одном отряде?",
        );
        let report = analyze(
            &world(vec![
                first,
                second,
                record("section-1", Kind::Lore, "Раздел I"),
                record("section-2", Kind::Lore, "Раздел II"),
            ]),
            options(AnalysisPreset::Detailed),
        );
        assert!(report
            .items
            .iter()
            .all(|item| !matches!(item.action, Some(MaintenanceAction::MergeRecords { .. }))));
    }

    #[test]
    fn numbered_aliases_with_leading_zero_can_merge() {
        let mut first = with_fact(
            record("scout-01", Kind::Character, "Разведчик 01"),
            "Роль",
            "Разведчик",
            5015,
            "Целых два разведчика в одном отряде?",
        );
        first.aliases.push("Разведчик §3622".into());
        let mut second = with_fact(
            record("scout-1", Kind::Character, "Разведчик 1"),
            "Роль",
            "Разведчик",
            5015,
            "Целых два разведчика в одном отряде?",
        );
        second.aliases.push("Разведчик ¶3628".into());
        let report = analyze(
            &world(vec![first, second]),
            options(AnalysisPreset::Detailed),
        );
        assert!(report
            .items
            .iter()
            .any(|item| matches!(item.action, Some(MaintenanceAction::MergeRecords { .. }))));
    }

    #[test]
    fn invariant_fact_conflicts_block_name_based_merge() {
        let mut first = with_fact(
            record("iphone", Kind::Lore, "Айфон"),
            "Состав",
            "Сахар",
            3802,
            "Самогон «Айфон» производится из сахара, а самогон «Айпод» — из пищевых отходов.",
        );
        first.aliases.push("Айпод".into());
        let second = with_fact(
            record("ipod", Kind::Lore, "Айпод"),
            "Состав",
            "Пищевые отходы",
            3802,
            "Самогон «Айфон» производится из сахара, а самогон «Айпод» — из пищевых отходов.",
        );
        let report = analyze(
            &world(vec![first, second]),
            options(AnalysisPreset::Detailed),
        );
        assert!(report
            .items
            .iter()
            .all(|item| !matches!(item.action, Some(MaintenanceAction::MergeRecords { .. }))));
    }

    #[test]
    fn time_specific_differences_do_not_block_alias_merge() {
        let mut first = with_fact(
            record("iphone", Kind::Lore, "Айфон"),
            "Состав",
            "Сахар",
            3802,
            "Самогон «Айфон» производится из сахара, а самогон «Айпод» — из пищевых отходов.",
        );
        first.facts[0].claim.time = Some("2020".into());
        first.aliases.push("Айпод".into());
        let mut second = with_fact(
            record("ipod", Kind::Lore, "Айпод"),
            "Состав",
            "Пищевые отходы",
            3802,
            "Самогон «Айфон» производится из сахара, а самогон «Айпод» — из пищевых отходов.",
        );
        second.facts[0].claim.time = Some("2021".into());
        let report = analyze(
            &world(vec![first, second]),
            options(AnalysisPreset::Detailed),
        );
        assert!(report
            .items
            .iter()
            .any(|item| matches!(item.action, Some(MaintenanceAction::MergeRecords { .. }))));
    }

    #[test]
    fn attributed_composition_differences_do_not_block_alias_merge() {
        let mut first = with_fact(
            record("iphone", Kind::Lore, "Айфон"),
            "Состав",
            "Сахар",
            3802,
            "Самогон «Айфон» производится из сахара, а самогон «Айпод» — из пищевых отходов.",
        );
        first.facts[0].claim.status = ClaimStatus::Attributed;
        first.facts[0].claim.attributed_to = Some("Рассказчик".into());
        first.aliases.push("Айпод".into());
        let second = with_fact(
            record("ipod", Kind::Lore, "Айпод"),
            "Состав",
            "Пищевые отходы",
            3802,
            "Самогон «Айфон» производится из сахара, а самогон «Айпод» — из пищевых отходов.",
        );
        let report = analyze(
            &world(vec![first, second]),
            options(AnalysisPreset::Detailed),
        );
        assert!(report
            .items
            .iter()
            .any(|item| matches!(item.action, Some(MaintenanceAction::MergeRecords { .. }))));
    }

    #[test]
    fn prefix_alias_can_be_found_from_shared_identity_evidence() {
        let short = with_fact(
            record("prof", Kind::Character, "Проф"),
            "Способность",
            "Гликолитический барьер",
            1540,
            "Действие «Гликолитического барьера» проявилось в изменении мышц Профессора.",
        );
        let full = with_fact(
            record("professor", Kind::Character, "Профессор"),
            "Способность",
            "Гликолитический барьер",
            1540,
            "Действие «Гликолитического барьера» проявилось в изменении мышц Профессора.",
        );
        let report = analyze(&world(vec![short, full]), options(AnalysisPreset::Detailed));
        assert!(report
            .items
            .iter()
            .any(|item| matches!(item.action, Some(MaintenanceAction::MergeRecords { .. }))));
    }

    #[test]
    fn prefix_without_shared_excerpt_is_review_only() {
        let short = with_fact(
            record("prof", Kind::Character, "Проф"),
            "Способность",
            "Гликолитический барьер",
            1388,
            "У него есть полезная способность — «Гликолитический барьер».",
        );
        let full = with_fact(
            record("professor", Kind::Character, "Профессор"),
            "Способность",
            "Гликолитический барьер (мышцы наливаются объёмом)",
            1540,
            "Действие «Гликолитического барьера» проявилось в том, что мышцы Профессора налились объёмом.",
        );
        let report = analyze(&world(vec![short, full]), options(AnalysisPreset::Detailed));
        assert!(
            report.items.iter().any(|item| {
                item.kind == MaintenanceKind::Duplicate
                    && item.action.is_none()
                    && item.detail.contains("ручн")
            }),
            "{:?}",
            report.items
        );
    }

    #[test]
    fn weak_candidates_do_not_hide_confirmed_alias_groups() {
        let short = with_fact(
            record("short", Kind::Character, "Prof"),
            "Ability",
            "Barrier",
            10,
            "Prof has a barrier.",
        );
        let full = with_fact(
            record("full", Kind::Character, "Professor"),
            "Ability",
            "Barrier with stronger muscles",
            11,
            "The Professor has a barrier with stronger muscles.",
        );
        let exact = record("exact", Kind::Character, "Professor.");
        let report = analyze(
            &world(vec![short, full, exact]),
            options(AnalysisPreset::Detailed),
        );
        assert!(report.items.iter().any(|item| {
            matches!(&item.action, Some(MaintenanceAction::MergeRecords { keep, duplicate })
                if keep.title == "Professor" && duplicate.title == "Professor.")
        }));
        assert!(report
            .items
            .iter()
            .any(|item| item.title == "Prof ← Professor" && item.action.is_none()));
    }

    #[test]
    fn short_or_collective_names_need_more_than_a_shared_category() {
        let singular = with_fact(
            record("raven", Kind::Lore, "Raven"),
            "category",
            "creature",
            7,
            "A Raven flew over the road.",
        );
        let plural = with_fact(
            record("ravens", Kind::Lore, "Ravens"),
            "category",
            "creature",
            8,
            "Ravens gathered near the tower.",
        );
        let report = analyze(
            &world(vec![singular, plural]),
            options(AnalysisPreset::Detailed),
        );
        assert!(report
            .items
            .iter()
            .all(|item| !matches!(item.action, Some(MaintenanceAction::MergeRecords { .. }))));
    }

    #[test]
    fn full_calendar_dates_produce_a_year_without_a_false_range() {
        assert_eq!(parse_years("9 июля 2026 года"), Some((2026, None, false)));
        assert_eq!(parse_years("08.09.2004"), Some((2004, None, false)));
        assert_eq!(
            parse_years("до 9 августа 2026 года"),
            Some((2026, None, false))
        );
        assert_eq!(
            parse_years("Около 1243–1245 г."),
            Some((1243, Some(1245), true))
        );
        assert_eq!(parse_years("415 год"), Some((415, None, false)));
    }

    #[test]
    fn presets_control_duplicate_precision() {
        let mut alias = record("alias", Kind::Character, "Александр");
        alias.aliases.push("Саша".into());
        let mut typo = record("typo", Kind::Character, "Саня");
        typo.aliases.push("Алексадр".into());
        let world = world(vec![record("sasha", Kind::Character, "Саша"), alias, typo]);
        assert!(analyze(&world, options(AnalysisPreset::Quick))
            .items
            .is_empty());
        assert_eq!(
            analyze(&world, options(AnalysisPreset::Balanced)).actionable(),
            1
        );
        let detailed = analyze(&world, options(AnalysisPreset::Detailed));
        assert!(
            detailed
                .items
                .iter()
                .any(|item| item.title.contains("Саня")),
            "{:?}",
            detailed.items
        );
        assert!(detailed
            .items
            .iter()
            .all(|item| matches!(item.action, Some(MaintenanceAction::MergeRecords { .. }))));
    }

    #[test]
    fn collective_cards_do_not_chain_different_people_into_one_duplicate_group() {
        let mut konstantin = record("konstantin", Kind::Character, "Константин");
        konstantin.aliases.push("Костян".into());
        let mut cheek_fura = record("cheek-fura", Kind::Character, "Щека и Фура");
        cheek_fura.aliases = vec!["Щека".into(), "Фура".into()];
        let mut fura_galya = record("fura-galya", Kind::Character, "Фура и Галя");
        fura_galya.aliases = vec!["Фура".into(), "Галя".into()];
        let world = world(vec![
            record("cheek", Kind::Character, "Щека"),
            record("fura", Kind::Character, "Фура"),
            record("galya", Kind::Character, "Галя"),
            cheek_fura,
            fura_galya,
            konstantin,
            record("kostyan", Kind::Character, "Костян"),
            record("prof", Kind::Character, "Проф"),
            record("prof-dot", Kind::Character, "Проф."),
        ]);
        let report = analyze(&world, options(AnalysisPreset::Balanced));
        assert_eq!(report.actionable(), 2, "{:?}", report.items);
        assert!(report.items.iter().all(|item| {
            item.title.contains("Константин")
                || item.title.contains("Костян")
                || item.title.contains("Проф")
        }));
    }

    #[test]
    fn fuzzy_matching_is_not_used_for_distinct_events() {
        let distinct = world(vec![
            record("sector-b", Kind::Event, "Назначение на охрану сектора В"),
            record("sector-l", Kind::Event, "Назначение на охрану сектора Л"),
            record("date-1", Kind::Event, "Текущая дата · §576"),
            record("date-2", Kind::Event, "Текущая дата · §276"),
        ]);
        assert!(analyze(&distinct, options(AnalysisPreset::Detailed))
            .items
            .is_empty());
        let identical = world(vec![
            record("first", Kind::Event, "Одинаковое событие"),
            record("second", Kind::Event, "Одинаковое событие"),
        ]);
        assert_eq!(
            analyze(&identical, options(AnalysisPreset::Detailed)).actionable(),
            1
        );
    }

    #[test]
    fn builds_neutral_relations_from_shared_evidence() {
        let proof = |id: &str| {
            let mut entry = record(id, Kind::Character, id);
            entry.facts.push(RecordFact {
                source_id: "source".into(),
                claim: Claim {
                    questions: vec![],
                    period: None,
                    field: "Роль".into(),
                    value: "Свидетель".into(),
                    status: ClaimStatus::Stated,
                    attributed_to: None,
                    time: None,
                    evidence: vec![Excerpt {
                        paragraph: 7,
                        quote: "Они вошли".into(),
                    }],
                },
            });
            entry
        };
        let mut world = world(vec![proof("Анна"), proof("Борис")]);
        world.sources.push(SourceInfo {
            id: "source".into(),
            title: "Глава".into(),
            paragraph_count: 10,
        });
        let balanced = analyze(&world, options(AnalysisPreset::Balanced));
        assert!(balanced.items.is_empty());
        let detailed = analyze(&world, options(AnalysisPreset::Detailed));
        assert_eq!(detailed.actionable(), 1);
        let Some(MaintenanceAction::AddRelation { relation }) = &detailed.items[0].action else {
            panic!("relation expected")
        };
        assert_eq!(relation.label, "Совместное упоминание");
        assert_eq!(relation.evidence.as_ref().unwrap().paragraph, 7);
    }

    #[test]
    fn detects_duplicate_relations_and_restores_calendar_dates() {
        let mut event = record("event", Kind::Event, "Встреча");
        event.timing.label = "Около 1243–1245 г.".into();
        let relation = Relation {
            id: "first".into(),
            source_id: "a".into(),
            target_id: "b".into(),
            label: "Знает".into(),
            directed: true,
            start_event_id: None,
            end_event_id: None,
            end_unknown: true,
            evidence: None,
        };
        let mut second = relation.clone();
        second.id = "second".into();
        let mut world = world(vec![
            event,
            record("a", Kind::Character, "A"),
            record("b", Kind::Character, "B"),
        ]);
        world.relations = vec![relation, second];
        let report = analyze(&world, options(AnalysisPreset::Quick));
        assert_eq!(report.actionable(), 2);
        assert!(report.items.iter().any(|item| matches!(
            item.action,
            Some(MaintenanceAction::UpdateTiming {
                timing: Timing {
                    year: Some(1243),
                    end_year: Some(1245),
                    approximate: true,
                    ..
                },
                ..
            })
        )));
        assert!(report
            .items
            .iter()
            .any(|item| matches!(item.action, Some(MaintenanceAction::RemoveRelation { .. }))));
    }

    #[test]
    fn an_unconfirmed_year_is_not_restored_from_a_computed_label() {
        let mut event = record("event", Kind::Event, "Письмо");
        event.timing.label = "2000 год".into();
        event.properties.insert(
            super::super::pipeline::UNVERIFIED_YEAR.into(),
            "2000".into(),
        );
        let report = analyze(&world(vec![event]), options(AnalysisPreset::Detailed));
        assert!(report.items.iter().all(|item| !matches!(
            item.action,
            Some(MaintenanceAction::UpdateTiming {
                timing: Timing { year: Some(_), .. },
                ..
            })
        )));
    }

    #[test]
    fn relation_periods_follow_the_relative_event_graph() {
        let first = record("first", Kind::Event, "First");
        let mut middle = record("middle", Kind::Event, "Middle");
        middle.timing.anchor_id = Some("first".into());
        middle.timing.order = Some(RelativeOrder::After);
        let mut last = record("last", Kind::Event, "Last");
        last.timing.anchor_id = Some("middle".into());
        last.timing.order = Some(RelativeOrder::After);
        let relation = Relation {
            id: "relation".into(),
            source_id: "a".into(),
            target_id: "b".into(),
            label: "Knows".into(),
            directed: true,
            start_event_id: Some("last".into()),
            end_event_id: Some("first".into()),
            end_unknown: false,
            evidence: None,
        };
        let mut world = world(vec![
            first,
            middle,
            last,
            record("a", Kind::Character, "A"),
            record("b", Kind::Character, "B"),
        ]);
        world.relations.push(relation);
        let report = analyze(
            &world,
            MaintenanceOptions {
                duplicates: false,
                relations: true,
                chronology: false,
                preset: AnalysisPreset::Quick,
            },
        );
        assert_eq!(report.items.len(), 1);
        assert!(report.items[0].title.starts_with("Противоречие периода"));
    }

    #[test]
    fn same_year_dates_define_conflict_but_fictional_months_stay_unordered() {
        let period = |year, start_label: &str, end_label: &str| {
            let mut start = record("start", Kind::Event, "Начало");
            start.timing.year = Some(year);
            start.timing.label = start_label.into();
            let mut end = record("end", Kind::Event, "Завершение");
            end.timing.year = Some(year);
            end.timing.label = end_label.into();
            let mut world = world(vec![start, end]);
            world.relations = vec![Relation {
                id: "period".into(),
                source_id: "start".into(),
                target_id: "end".into(),
                label: "Период".into(),
                directed: true,
                start_event_id: Some("start".into()),
                end_event_id: Some("end".into()),
                end_unknown: false,
                evidence: None,
            }];
            analyze(&world, options(AnalysisPreset::Quick))
        };
        let conflict = period(2026, "9 августа 2026 года", "8 августа 2026 года");
        assert!(
            conflict.items.iter().any(|item| {
                item.title.contains("Противоречие периода") && item.action.is_none()
            }),
            "{:?}",
            conflict.items
        );
        for (start, end) in [("2026-08-09", "2026-08-08"), ("13.09.2026", "12.09.2026")] {
            let conflict = period(2026, start, end);
            assert!(
                conflict.items.iter().any(|item| {
                    item.title.contains("Противоречие периода") && item.action.is_none()
                }),
                "{start} -> {end}: {:?}",
                conflict.items
            );
        }
        let fictional = period(752, "17 Актар 752 года", "18 Актар 752 года");
        assert!(
            !fictional
                .items
                .iter()
                .any(|item| item.title.contains("Противоречие периода")),
            "{:?}",
            fictional.items
        );
    }

    #[test]
    fn different_historical_periods_of_one_relation_are_not_duplicates() {
        let relation = |id: &str, start: &str, end: &str| Relation {
            id: id.into(),
            source_id: "a".into(),
            target_id: "b".into(),
            label: "Rules".into(),
            directed: true,
            start_event_id: Some(start.into()),
            end_event_id: Some(end.into()),
            end_unknown: false,
            evidence: None,
        };
        let mut world = world(vec![
            record("e1", Kind::Event, "Era one begins"),
            record("e2", Kind::Event, "Era one ends"),
            record("e3", Kind::Event, "Era two begins"),
            record("e4", Kind::Event, "Era two ends"),
            record("a", Kind::Character, "A"),
            record("b", Kind::Character, "B"),
        ]);
        world.relations = vec![
            relation("first", "e1", "e2"),
            relation("second", "e3", "e4"),
        ];
        let report = analyze(
            &world,
            MaintenanceOptions {
                duplicates: false,
                relations: true,
                chronology: false,
                preset: AnalysisPreset::Quick,
            },
        );
        assert!(report.items.is_empty());
    }

    #[test]
    fn relation_boundaries_must_be_active_events_with_consistent_end_status() {
        let mut archived = record("archived", Kind::Event, "Old era");
        archived.archived = true;
        let relation = Relation {
            id: "relation".into(),
            source_id: "a".into(),
            target_id: "b".into(),
            label: "Rules".into(),
            directed: true,
            start_event_id: Some("not-event".into()),
            end_event_id: Some("archived".into()),
            end_unknown: true,
            evidence: None,
        };
        let mut world = world(vec![
            record("not-event", Kind::Character, "Not an event"),
            archived,
            record("a", Kind::Character, "A"),
            record("b", Kind::Character, "B"),
        ]);
        world.relations.push(relation);
        let report = analyze(
            &world,
            MaintenanceOptions {
                duplicates: false,
                relations: true,
                chronology: false,
                preset: AnalysisPreset::Quick,
            },
        );
        assert_eq!(report.items.len(), 3, "{:?}", report.items);
        assert!(report
            .items
            .iter()
            .any(|item| item.detail.contains("не является событием")));
        assert!(report
            .items
            .iter()
            .any(|item| item.detail.contains("архивировано")));
        assert!(report.items.iter().any(|item| matches!(
            &item.action,
            Some(MaintenanceAction::UpdateRelation { before, after })
                if before.end_unknown && !after.end_unknown && before.end_event_id == after.end_event_id
        )));
    }

    #[test]
    fn duplicate_relations_ignore_direction_layout_for_undirected_edges_and_punctuation() {
        let first = Relation {
            id: "first".into(),
            source_id: "a".into(),
            target_id: "b".into(),
            label: "Knows".into(),
            directed: false,
            start_event_id: None,
            end_event_id: None,
            end_unknown: true,
            evidence: None,
        };
        let mut second = first.clone();
        second.id = "second".into();
        second.source_id = "b".into();
        second.target_id = "a".into();
        second.label = " knows. ".into();
        let mut world = world(vec![
            record("a", Kind::Character, "A"),
            record("b", Kind::Character, "B"),
        ]);
        world.relations = vec![first, second];
        let report = analyze(
            &world,
            MaintenanceOptions {
                duplicates: false,
                relations: true,
                chronology: false,
                preset: AnalysisPreset::Quick,
            },
        );
        assert_eq!(report.actionable(), 1);
        assert!(matches!(
            report.items[0].action,
            Some(MaintenanceAction::RemoveRelation { .. })
        ));
    }

    #[test]
    fn reports_chronology_conflicts_without_rewriting_dates() {
        let mut before = record("before", Kind::Event, "Раннее");
        before.timing.year = Some(1300);
        before.timing.anchor_id = Some("after".into());
        before.timing.order = Some(RelativeOrder::Before);
        let mut after = record("after", Kind::Event, "Позднее");
        after.timing.year = Some(1200);
        after.timing.anchor_id = Some("before".into());
        after.timing.order = Some(RelativeOrder::Before);
        let report = analyze(
            &world(vec![before, after]),
            options(AnalysisPreset::Balanced),
        );
        assert!(report
            .items
            .iter()
            .any(|item| item.title.starts_with("Цикл")));
        assert!(report
            .items
            .iter()
            .any(|item| item.title.starts_with("Дата противоречит")));
        assert!(!report
            .items
            .iter()
            .any(|item| matches!(item.action, Some(MaintenanceAction::UpdateTiming { .. }))));
    }

    #[test]
    fn explicit_relative_time_combines_date_and_a_unique_anchor() {
        let mut recovery = record("recovery", Kind::Event, "Recovery");
        recovery.timing.label = "09.07.2026, three days after the Battle".into();
        let report = analyze(
            &world(vec![record("battle", Kind::Event, "Battle"), recovery]),
            options(AnalysisPreset::Balanced),
        );
        assert_eq!(report.actionable(), 1, "{:?}", report.items);
        let Some(MaintenanceAction::UpdateTiming { timing, .. }) = &report.items[0].action else {
            panic!("timing expected")
        };
        assert_eq!(timing.year, Some(2026));
        assert_eq!(timing.end_year, None);
        assert_eq!(timing.anchor_id.as_deref(), Some("battle"));
        assert_eq!(timing.order, Some(RelativeOrder::After));

        let mut ambiguous = record("recovery", Kind::Event, "Recovery");
        ambiguous.timing.label = "after the Battle".into();
        let report = analyze(
            &world(vec![
                record("battle-1", Kind::Event, "Battle"),
                record("battle-2", Kind::Event, "Battle"),
                ambiguous,
            ]),
            MaintenanceOptions {
                duplicates: false,
                relations: false,
                chronology: true,
                preset: AnalysisPreset::Balanced,
            },
        );
        assert_eq!(report.actionable(), 0);
    }

    #[test]
    fn detailed_pipeline_suggests_narrative_order_only_as_a_reviewable_proposal() {
        let mut first = record("first", Kind::Event, "Начало");
        first.source_id = Some("source".into());
        first.timing.chapter = Some(1);
        let mut second = record("second", Kind::Event, "Следующее");
        second.source_id = Some("source".into());
        second.timing.chapter = Some(2);
        let report = analyze(
            &world(vec![first, second]),
            options(AnalysisPreset::Detailed),
        );
        let item = report
            .items
            .iter()
            .find(|item| item.title == "Сопоставить порядок: Следующее")
            .unwrap();
        assert!(item.detail.contains("флэшбек"));
        let Some(MaintenanceAction::UpdateTiming { timing, .. }) = &item.action else {
            panic!("timing expected")
        };
        assert_eq!(timing.anchor_id.as_deref(), Some("first"));
        assert_eq!(timing.order, Some(RelativeOrder::After));
    }
}
