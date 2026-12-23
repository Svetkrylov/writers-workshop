use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
};

#[derive(Clone, Copy, Serialize)]
pub(super) struct Passage<'a> {
    pub paragraph: u32,
    pub text: &'a str,
    pub mode: &'static str,
}

pub(super) struct ScenePart<'a> {
    pub passages: Vec<Passage<'a>>,
    pub scene: usize,
    pub continues_scene: bool,
    pub ends_scene: bool,
}

enum SplitStrategy<'a> {
    Size,
    Greedy,
    Inferred(&'a BTreeSet<u32>),
    Balanced,
    Comic,
}

pub(super) fn split<'a>(
    body: &'a str,
    budget: usize,
    scope: &[RangeInclusive<u32>],
) -> Vec<ScenePart<'a>> {
    split_with(body, budget, scope, SplitStrategy::Size)
}

pub(super) fn split_semantic<'a>(
    body: &'a str,
    budget: usize,
    scope: &[RangeInclusive<u32>],
) -> Vec<ScenePart<'a>> {
    split_with(body, budget, scope, SplitStrategy::Greedy)
}

pub(super) fn split_balanced<'a>(
    body: &'a str,
    budget: usize,
    scope: &[RangeInclusive<u32>],
) -> Vec<ScenePart<'a>> {
    split_with(body, budget, scope, SplitStrategy::Balanced)
}

pub(super) fn split_comic<'a>(
    body: &'a str,
    budget: usize,
    scope: &[RangeInclusive<u32>],
) -> Vec<ScenePart<'a>> {
    split_with(body, budget, scope, SplitStrategy::Comic)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SemanticAlgorithm {
    DynamicProgramming,
    EntityDynamicProgramming,
    Ensemble,
}

pub(super) fn split_semantic_with<'a>(
    body: &'a str,
    budget: usize,
    scope: &[RangeInclusive<u32>],
    algorithm: SemanticAlgorithm,
) -> Vec<ScenePart<'a>> {
    let plan = boundary_plan(body, scope, budget, algorithm);
    split_with(body, budget, scope, SplitStrategy::Inferred(&plan))
}

fn split_with<'a>(
    body: &'a str,
    budget: usize,
    scope: &[RangeInclusive<u32>],
    strategy: SplitStrategy<'_>,
) -> Vec<ScenePart<'a>> {
    let mut groups = vec![Vec::new()];
    let mut scene = 1;
    let mut scenes = vec![scene];
    let mut used = 0;
    let mut has_content = false;
    let mut previous_paragraph = None;
    let mut ranges: Vec<_> = scope.iter().filter(|range| !range.is_empty()).collect();
    ranges.sort_unstable_by_key(|range| *range.start());
    let mut range_index = 0;
    let mut lines = body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .enumerate()
        .peekable();
    while let Some((index, line)) = lines.next() {
        let paragraph = index as u32 + 1;
        if !scope.is_empty() {
            while ranges
                .get(range_index)
                .is_some_and(|range| *range.end() < paragraph)
            {
                range_index += 1;
            }
            let Some(range) = ranges.get(range_index) else {
                break;
            };
            if paragraph < *range.start() {
                continue;
            }
        }
        if matches!(strategy, SplitStrategy::Comic)
            && line.strip_prefix("Глава ").is_some_and(|n| n.parse::<u32>().is_ok())
            && lines.peek().is_some_and(|(_, next)| crate::library::is_comic_frame(next))
        {
            // The archive assigns a chapter-shaped heading to every page for chronology.
            // It is not a story boundary and the frame already carries the page number.
            previous_paragraph = Some(paragraph);
            continue;
        }
        let marker = starts_scene(line);
        let boundary = previous_paragraph.is_some_and(|previous| previous + 1 < paragraph)
            || marker
            || matches!(strategy, SplitStrategy::Inferred(plan) if plan.contains(&paragraph));
        previous_paragraph = Some(paragraph);
        if boundary && has_content {
            scene += 1;
            has_content = false;
            groups.push(Vec::new());
            scenes.push(scene);
            used = 0;
        }
        let mut rest = line;
        while !rest.is_empty() {
            let mut end = rest.floor_char_boundary(rest.len().min(budget));
            if end < rest.len() {
                if let Some(space) = rest[..end]
                    .rfind(char::is_whitespace)
                    .filter(|pos| *pos > end / 2)
                {
                    end = space;
                }
            }
            if used > 0 && used + end + 48 > budget {
                let mut split_semantically = false;
                if matches!(strategy, SplitStrategy::Greedy | SplitStrategy::Inferred(_)) {
                    let split = preferred_split(groups.last().unwrap(), budget);
                    if split > 0 && split < groups.last().unwrap().len() {
                        let tail = groups.last_mut().unwrap().split_off(split);
                        used = tail.iter().map(|passage| passage.text.len() + 48).sum();
                        groups.push(tail);
                        scenes.push(scene);
                        split_semantically = true;
                    }
                }
                if !split_semantically || used + end + 48 > budget {
                    groups.push(Vec::new());
                    scenes.push(scene);
                    used = 0;
                }
            }
            groups.last_mut().unwrap().push(Passage {
                paragraph,
                text: rest[..end].trim(),
                mode: "target",
            });
            used += end + 48;
            rest = rest[end..].trim_start();
        }
        has_content |= !marker;
    }

    let groups: Vec<_> = groups.into_iter().zip(scenes).collect();
    let groups = if matches!(strategy, SplitStrategy::Balanced | SplitStrategy::Comic) {
        balance_scene_parts(groups, budget)
    } else {
        groups
    };
    let mut parts = Vec::with_capacity(groups.len());
    let mut remaining = groups.into_iter().peekable();
    let mut previous: Option<Passage<'_>> = None;
    let mut previous_scene = None;
    let adjacency = if matches!(strategy, SplitStrategy::Comic) { 2 } else { 1 };
    while let Some((group, scene)) = remaining.next() {
        let last = group.last().copied();
        let next_part = remaining.peek();
        let mut passages = Vec::with_capacity(group.len() + 2);
        if let Some(previous) = previous.filter(|previous| {
            group
                .first()
                .is_some_and(|first| previous.paragraph + adjacency >= first.paragraph)
        }) {
            let start = previous
                .text
                .ceil_char_boundary(previous.text.len().saturating_sub(480));
            passages.push(Passage {
                text: &previous.text[start..],
                mode: "context",
                ..previous
            });
        }
        passages.extend(group);
        if let Some(next) = next_part
            .and_then(|(group, _)| group.first())
            .filter(|next| last.is_some_and(|last| last.paragraph + adjacency >= next.paragraph))
        {
            let end = next.text.floor_char_boundary(next.text.len().min(480));
            passages.push(Passage {
                text: &next.text[..end],
                mode: "context",
                ..*next
            });
        }
        parts.push(ScenePart {
            passages,
            scene,
            continues_scene: previous_scene == Some(scene),
            ends_scene: next_part.map(|(_, next_scene)| *next_scene) != Some(scene),
        });
        previous = last;
        previous_scene = Some(scene);
    }
    parts
}

fn balance_scene_parts<'a>(
    groups: Vec<(Vec<Passage<'a>>, usize)>,
    budget: usize,
) -> Vec<(Vec<Passage<'a>>, usize)> {
    let mut parts = Vec::with_capacity(groups.len());
    for scene in groups.chunk_by(|left, right| left.1 == right.1) {
        if let [part] = scene {
            parts.push(part.clone());
            continue;
        }
        let passages: Vec<_> = scene.iter().flat_map(|(part, _)| part.iter().copied()).collect();
        let count = passages.len();
        let boundary_strength: Vec<_> = (0..count)
            .map(|index| {
                if index == 0 || passages[index - 1].paragraph == passages[index].paragraph {
                    0.0
                } else {
                    semantic_distance(&passages, index)
                }
            })
            .collect();
        let mut cost = vec![(usize::MAX, f64::INFINITY); count + 1];
        let mut previous = vec![0; count + 1];
        cost[0] = (0, 0.0);
        for end in 1..=count {
            let mut used = 0;
            for start in (0..end).rev() {
                used += passages[start].text.len() + 48;
                if used > budget && start + 1 < end {
                    break;
                }
                // Minimize requests before preferring similarly sized parts and stronger cuts.
                let fill = used as f64 / budget as f64;
                let candidate = (
                    cost[start].0 + 1,
                    cost[start].1 + fill * fill - 0.12 * boundary_strength[start],
                );
                if candidate < cost[end] {
                    cost[end] = candidate;
                    previous[end] = start;
                }
            }
        }
        let mut end = count;
        let mut ranges = Vec::new();
        while end > 0 {
            let start = previous[end];
            ranges.push(start..end);
            end = start;
        }
        for range in ranges.into_iter().rev() {
            parts.push((passages[range].to_vec(), scene[0].1));
        }
    }
    parts
}

pub(super) fn coverage_ranges(passages: &[Passage<'_>]) -> Option<[[u32; 2]; 3]> {
    let (first, last) = coverage_bounds(passages)?;
    let width = last - first + 1;
    let middle = first + width / 3;
    let ending = first + 2 * width / 3;
    Some([[first, middle - 1], [middle, ending - 1], [ending, last]])
}

pub(super) fn quick_coverage_ranges(passages: &[Passage<'_>]) -> Option<Vec<[u32; 2]>> {
    let (first, last) = coverage_bounds(passages)?;
    let width = last - first + 1;
    let count = width.div_ceil(8).clamp(3, 8);
    Some((0..count)
        .map(|index| [first + width * index / count, first + width * (index + 1) / count - 1])
        .collect())
}

pub(super) fn quick_interior_quotes<'a>(passages: &[Passage<'a>]) -> Vec<(u32, &'a str)> {
    let mut candidates: Vec<_> = passages
        .iter()
        .filter(|line| line.mode == "target" && line.text.len() >= 512)
        .filter_map(|line| {
            let sentences: Vec<_> = line
                .text
                .split_inclusive(['.', '!', '?', '。', '！', '？'])
                .map(str::trim)
                .filter(|sentence| !sentence.is_empty())
                .collect();
            if sentences.len() < 5 {
                return None;
            }
            let middle = sentences[sentences.len() / 2];
            let end = middle.floor_char_boundary(middle.len().min(256));
            Some((line.text.len(), line.paragraph, &middle[..end]))
        })
        .collect();
    candidates.sort_unstable_by_key(|&(length, paragraph, _)| (std::cmp::Reverse(length), paragraph));
    candidates.truncate(4);
    candidates.sort_unstable_by_key(|&(_, paragraph, _)| paragraph);
    candidates
        .into_iter()
        .map(|(_, paragraph, quote)| (paragraph, quote))
        .collect()
}

pub(super) fn quick_boundary_quote<'a>(part: &ScenePart<'a>) -> Option<(u32, &'a str)> {
    if part.ends_scene {
        return None;
    }
    let tail = part.passages.iter().rfind(|line| line.mode == "target")?;
    let end = tail.text.floor_char_boundary(tail.text.len().min(256));
    Some((tail.paragraph, &tail.text[..end]))
}

pub(super) fn quick_dialogue_quotes<'a>(passages: &[Passage<'a>]) -> Vec<(u32, &'a str)> {
    let (emphatic, ordinary): (Vec<&Passage<'a>>, Vec<&Passage<'a>>) = passages
        .iter()
        .filter(|line| line.mode == "target" && line.text.len() >= 175)
        .filter(|line| match line.text.chars().next() {
            Some('—' | '–') => line.text.matches(['—', '–']).nth(2).is_some(),
            Some('"' | '“' | '«' | '„' | '「' | '『') => {
                line.text.contains(['”', '»', '」', '』'])
                    || line.text.matches('"').nth(1).is_some()
            }
            _ => false,
        })
        .partition(|line| line.text.contains(['!', '！']));
    let mut candidates: Vec<_> = emphatic
        .into_iter()
        .rev()
        .take(2)
        .chain(ordinary.into_iter().rev().take(2))
        .collect();
    // A longer announcement can end with its attribution instead of resuming after it.
    let announcement = passages
        .iter()
        .filter(|line| line.mode == "target" && line.text.len() >= 175)
        .rfind(|line| {
            let Some(speech) = line.text.strip_prefix(['—', '–']) else {
                return false;
            };
            let Some((spoken, remainder)) = speech
                .split_once(" – ")
                .or_else(|| speech.split_once(" — "))
            else {
                return false;
            };
            !remainder.contains(['—', '–'])
                && spoken.matches(['.', '!', '。', '！']).nth(1).is_some()
        });
    if let Some(line) = announcement {
        if !candidates
            .iter()
            .any(|candidate| candidate.paragraph == line.paragraph)
        {
            candidates.push(line);
        }
    }
    candidates.sort_unstable_by_key(|line| line.paragraph);
    candidates
        .into_iter()
        .map(|line| {
            let end = line.text.floor_char_boundary(line.text.len().min(384));
            (line.paragraph, &line.text[..end])
        })
        .collect()
}

fn coverage_bounds(passages: &[Passage<'_>]) -> Option<(u32, u32)> {
    let mut paragraphs = passages
        .iter()
        .filter(|line| line.mode == "target" && !starts_scene(line.text))
        .map(|line| line.paragraph);
    let first = paragraphs.next()?;
    let last = paragraphs.next_back()?;
    (last - first + 1 >= 9).then_some((first, last))
}

fn preferred_split(group: &[Passage<'_>], budget: usize) -> usize {
    if group.len() < 3 {
        return group.len();
    }
    let mut used = 0;
    let mut best = None;
    for (index, passage) in group.iter().enumerate().take(group.len() - 1) {
        used += passage.text.len() + 48;
        if used < budget / 2 {
            continue;
        }
        let split = index + 1;
        let score = semantic_distance(group, split);
        if best.is_none_or(|(_, best_score)| score > best_score) {
            best = Some((split, score));
        }
    }
    best.map_or(group.len(), |(split, _)| split)
}

fn semantic_distance(group: &[Passage<'_>], split: usize) -> f64 {
    let mut left = BTreeMap::new();
    let mut right = BTreeMap::new();
    for passage in group[..split].iter().rev().take(4) {
        add_terms(&mut left, passage.text);
    }
    for passage in group[split..].iter().take(4) {
        add_terms(&mut right, passage.text);
    }
    let dot: f64 = left
        .iter()
        .filter_map(|(term, count)| right.get(term).map(|other| count * other))
        .map(|product| f64::from(product))
        .sum();
    let norm = |terms: &BTreeMap<String, u32>| {
        terms
            .values()
            .map(|count| f64::from(count * count))
            .sum::<f64>()
            .sqrt()
    };
    let similarity = dot / (norm(&left) * norm(&right)).max(f64::EPSILON);
    1.0 - similarity
}

fn add_terms(terms: &mut BTreeMap<String, u32>, text: &str) {
    for word in text.split(|character: char| !character.is_alphanumeric()) {
        let word = word.to_lowercase();
        // Word boundaries in these scripts are not reliably marked with spaces.
        let mut previous = None;
        for character in word.chars() {
            if matches!(character,
                '\u{0e00}'..='\u{0eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}'
                | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'
                | '\u{20000}'..='\u{323af}')
            {
                if let Some(first) = previous {
                    *terms.entry(String::from_iter([first, character])).or_default() += 1;
                }
                previous = Some(character);
            } else {
                previous = None;
            }
        }
        if word.is_empty() || stopword(&word) {
            continue;
        }
        if word.chars().count() < 3 && !word.chars().any(|character| character.is_numeric()) {
            continue;
        }
        *terms.entry(word).or_default() += 1;
    }
}

fn stopword(word: &str) -> bool {
    matches!(
        word,
        "и" | "в" | "во" | "на" | "но" | "не" | "что" | "он" | "она" | "оно" | "они"
            | "я" | "ты" | "мы" | "вы" | "это" | "этот" | "эта" | "эти" | "тот" | "та"
            | "те" | "как" | "а" | "то" | "все" | "его" | "её" | "их" | "от" | "до"
            | "по" | "за" | "из" | "у" | "с" | "со" | "же" | "бы" | "ли" | "для"
            | "при" | "про" | "над" | "под" | "или" | "если" | "когда" | "там" | "здесь"
            | "the" | "and" | "but" | "for" | "with" | "from" | "that" | "this" | "are"
            | "was" | "were" | "have" | "has" | "had" | "not" | "you" | "your" | "his"
            | "her" | "him" | "she" | "he" | "they" | "them" | "into" | "out" | "all"
    )
}

#[derive(Clone, Copy, Default)]
struct BoundaryFeature {
    lexical: f64,
    entity: f64,
    temporal: f64,
}

fn boundary_plan(
    body: &str,
    scope: &[RangeInclusive<u32>],
    budget: usize,
    algorithm: SemanticAlgorithm,
) -> BTreeSet<u32> {
    let paragraphs: Vec<_> = body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .enumerate()
        .filter_map(|(index, text)| {
            let paragraph = index as u32 + 1;
            (scope.is_empty()
                || scope.iter().any(|range| range.contains(&paragraph)))
            .then_some((paragraph, text))
        })
        .collect();
    if paragraphs.len() < 3 {
        return BTreeSet::new();
    }
    let features: Vec<_> = (0..paragraphs.len())
        .map(|index| boundary_feature(&paragraphs, index))
        .collect();
    match algorithm {
        SemanticAlgorithm::DynamicProgramming => dynamic_boundaries(&paragraphs, budget, &features, false),
        SemanticAlgorithm::EntityDynamicProgramming => dynamic_boundaries(&paragraphs, budget, &features, true),
        SemanticAlgorithm::Ensemble => ensemble_boundaries(&paragraphs, budget, &features),
    }
}

fn boundary_feature(paragraphs: &[(u32, &str)], index: usize) -> BoundaryFeature {
    if index == 0 || index >= paragraphs.len() {
        return BoundaryFeature::default();
    }
    let left: Vec<_> = paragraphs[..index]
        .iter()
        .rev()
        .take(4)
        .map(|row| row.1)
        .collect();
    let right: Vec<_> = paragraphs[index..]
        .iter()
        .take(4)
        .map(|row| row.1)
        .collect();
    let current = paragraphs[index].1.to_lowercase();
    let temporal = [
        "на следующий день",
        "на следующее утро",
        "на рассвете",
        "позже",
        "позднее",
        "спустя",
        "через час",
        "через день",
    ]
    .into_iter()
    .any(|marker| current.contains(marker)) as u8;
    BoundaryFeature {
        lexical: text_distance(&left, &right),
        entity: entity_distance(&left, &right),
        temporal: f64::from(temporal),
    }
}

fn text_distance(left: &[&str], right: &[&str]) -> f64 {
    let mut left_terms = BTreeMap::new();
    let mut right_terms = BTreeMap::new();
    for text in left {
        add_terms(&mut left_terms, text);
    }
    for text in right {
        add_terms(&mut right_terms, text);
    }
    let dot: f64 = left_terms
        .iter()
        .filter_map(|(term, count)| right_terms.get(term).map(|other| count * other))
        .map(|product| f64::from(product))
        .sum();
    let norm = |terms: &BTreeMap<String, u32>| {
        terms
            .values()
            .map(|count| f64::from(count * count))
            .sum::<f64>()
            .sqrt()
    };
    let similarity = dot / (norm(&left_terms) * norm(&right_terms)).max(f64::EPSILON);
    1.0 - similarity
}

fn entity_distance(left: &[&str], right: &[&str]) -> f64 {
    let names = |texts: &[&str]| {
        let mut names = BTreeSet::new();
        for text in texts {
            for word in text.split(|character: char| !character.is_alphanumeric()) {
                let mut characters = word.chars();
                if characters.next().is_some_and(char::is_uppercase)
                    && word.chars().count() >= 3
                {
                    let word = word.to_lowercase();
                    if !stopword(&word) {
                        names.insert(word);
                    }
                }
            }
        }
        names
    };
    let left = names(left);
    let right = names(right);
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    let shared = left.intersection(&right).count();
    let distinct = left.union(&right).count();
    1.0 - shared as f64 / distinct as f64
}

fn feature_strength(feature: BoundaryFeature, entity: bool) -> f64 {
    if entity {
        feature.lexical * 0.6 + feature.entity * 0.75 + feature.temporal * 0.15
    } else {
        feature.lexical + feature.temporal * 0.15
    }
}

fn normalized_strengths(raw: &[f64], radius: usize) -> Vec<f64> {
    let positive: Vec<_> = raw.iter().copied().filter(|value| *value > 0.0).collect();
    if positive.is_empty() {
        return vec![0.0; raw.len()];
    }
    let mean = positive.iter().sum::<f64>() / positive.len() as f64;
    let deviation = (positive
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / positive.len() as f64)
        .sqrt();
    let threshold = (mean + deviation * 0.35).clamp(0.15, 0.9);
    raw.iter()
        .enumerate()
        .map(|(index, value)| {
            if *value < threshold {
                return 0.0;
            }
            let first = index.saturating_sub(radius);
            let last = (index + radius + 1).min(raw.len());
            if raw[first..last]
                .iter()
                .any(|other| other > value)
            {
                return 0.0;
            }
            ((value - threshold) / (1.0 - threshold)).clamp(0.0, 1.0)
        })
        .collect()
}

fn dynamic_boundaries(
    paragraphs: &[(u32, &str)],
    budget: usize,
    features: &[BoundaryFeature],
    entity: bool,
) -> BTreeSet<u32> {
    let raw: Vec<_> = features
        .iter()
        .map(|feature| feature_strength(*feature, entity))
        .collect();
    let strengths = normalized_strengths(&raw, 1);
    let count = paragraphs.len();
    let mut costs = vec![f64::INFINITY; count + 1];
    let mut previous = vec![0; count + 1];
    costs[0] = 0.0;
    for end in 1..=count {
        let mut used = 0;
        for start in (0..end).rev() {
            used += paragraphs[start].1.len() + 48;
            if used > budget && start + 1 < end {
                break;
            }
            let ratio = used as f64 / budget as f64;
            let minimum = budget as f64 / 4.0;
            let small_penalty = if used as f64 >= minimum {
                0.0
            } else {
                1.5 * (1.0 - used as f64 / minimum).powi(2)
            };
            let reward = if end < count { strengths[end] } else { 0.0 };
            let cost = (0.8 + 0.7 * ratio * ratio + small_penalty - reward).max(0.05);
            let candidate = costs[start] + cost;
            if candidate < costs[end] {
                costs[end] = candidate;
                previous[end] = start;
            }
        }
    }
    let mut result = BTreeSet::new();
    let mut end = count;
    while end > 0 {
        let start = previous[end];
        if start > 0 {
            result.insert(paragraphs[start].0);
        }
        end = start;
    }
    result
}

fn ensemble_boundaries(
    paragraphs: &[(u32, &str)],
    budget: usize,
    features: &[BoundaryFeature],
) -> BTreeSet<u32> {
    let raw: Vec<_> = features
        .iter()
        .map(|feature| {
            feature.lexical * 0.75 + feature.entity * 0.45 + feature.temporal * 0.2
        })
        .collect();
    let strengths = normalized_strengths(&raw, 2);
    let mut remaining = vec![0; paragraphs.len() + 1];
    for (index, (_, text)) in paragraphs.iter().enumerate().rev() {
        remaining[index] = remaining[index + 1] + text.len() + 48;
    }
    let mut result = BTreeSet::new();
    let mut used = 0;
    for (index, strength) in strengths.iter().copied().enumerate() {
        if index > 0 {
            used += paragraphs[index - 1].1.len() + 48;
        }
        if index == 0 || index + 1 >= paragraphs.len() {
            continue;
        }
        let large_enough = used >= budget / 3 || (used >= budget / 5 && strength >= 0.7);
        let leaves_tail = remaining[index] >= budget / 4 || used >= budget * 3 / 4;
        if strength >= 0.35 && large_enough && leaves_tail {
            result.insert(paragraphs[index].0);
            used = 0;
        }
    }
    result
}

pub(super) fn starts_scene(text: &str) -> bool {
    let rule = text.chars().filter(|character| !character.is_whitespace());
    if matches!(text.trim(), "⁂" | "※")
        || (rule.clone().take(3).count() == 3 && rule.clone().all(|character| {
            matches!(character, '*' | '-' | '_' | '–' | '—' | '─' | '·' | '•' | '◆')
        }))
    {
        return true;
    }
    let stripped = text.trim_matches(|c: char| matches!(c, '#' | '*' | '_' | ' '));
    if stripped.is_empty() || matches!(stripped, "---" | "— — —" | "⁂") {
        return true;
    }
    let lower = stripped.to_lowercase();
    lower.starts_with("глава ")
        || lower.starts_with("chapter ")
        || matches!(
            lower.as_str(),
            "пролог" | "эпилог" | "prologue" | "epilogue"
        )
        || (text.starts_with('*')
            && text.ends_with('*')
            && (lower.contains(" года") || lower.contains(" г.") || lower.contains("year ")))
}

pub(super) fn chapter_headings(body: &str) -> BTreeMap<u32, u32> {
    let headings: BTreeMap<_, _> = super::chapters::find(body)
        .into_iter()
        .map(|chapter| (*chapter.paragraphs.start(), chapter.number))
        .collect();
    // Numbering may restart in another volume. A printed local chapter number
    // cannot be used as the manuscript-wide coordinate in that case.
    if headings
        .values()
        .zip(headings.values().skip(1))
        .any(|(a, b)| a >= b)
    {
        BTreeMap::new()
    } else {
        headings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_quotes_keep_an_exact_sentence_inside_long_target_paragraphs() {
        let boundary = "遠くで鐘が鳴る。".repeat(4);
        let middle = "霧で灯台の明かりが見えない。";
        let text = format!("{boundary}{middle}{boundary}").repeat(3);
        let passages = [
            Passage { paragraph: 1, text: &text, mode: "context" },
            Passage { paragraph: 2, text: &text, mode: "target" },
            Passage { paragraph: 3, text: middle, mode: "target" },
        ];
        assert_eq!(quick_interior_quotes(&passages), [(2, middle)]);
        let mut part = ScenePart {
            passages: passages.to_vec(),
            scene: 1,
            continues_scene: false,
            ends_scene: false,
        };
        assert_eq!(quick_boundary_quote(&part), Some((3, middle)));
        part.ends_scene = true;
        assert_eq!(quick_boundary_quote(&part), None);
    }

    #[test]
    fn quick_quotes_include_attributed_speech_only_from_the_target() {
        let attributed = concat!(
            "– Погоди! – предупредила смотрительница. ",
            "– В нижнем зале вода уже поднялась выше порога, поэтому выносите ящики через лестницу во двор."
        );
        let other = "\"Wait!\" The keeper waved to the group by the door. ";
        let context = other.repeat(5);
        let announcement = concat!(
            "– Осталось три минуты. Автобус отправится ровно в полночь. ",
            "Билеты проверят прямо перед посадкой, – сообщила проводница."
        );
        let passages = [
            Passage { paragraph: 1, text: &context, mode: "context" },
            Passage { paragraph: 2, text: attributed, mode: "target" },
            Passage { paragraph: 3, text: "The keeper waved to the others.", mode: "target" },
            Passage { paragraph: 4, text: announcement, mode: "target" },
        ];
        assert_eq!(quick_dialogue_quotes(&passages), [(2, attributed), (4, announcement)]);
    }

    #[test]
    fn coverage_and_budget_work_without_chapter_headings_or_spaces_between_words() {
        let text = concat!(
            "雨が森に降る。\n森に雨が戻る。\n石段が濡れる。\n道を歩いた。\n風が強くなる。\n",
            "遠くで鐘が鳴る。\n海に向かう。\n波が岸を打つ。\n小舟が戻る。\n星が見える。\n",
            "◇ 船の灯り。"
        );
        let parts = split_balanced(text, 16384, &[]);
        assert_eq!(parts.len(), 1);
        assert_eq!(coverage_ranges(&parts[0].passages), Some([[1, 3], [4, 7], [8, 11]]));
        let parts = split_balanced(text, 380, &[]);
        let paragraphs: Vec<_> = parts.iter().flat_map(|part| &part.passages)
            .filter(|line| line.mode == "target").map(|line| line.paragraph).collect();
        assert_eq!(paragraphs, (1..=11).collect::<Vec<_>>());
        assert!(parts.iter().all(|part| part.scene == 1));
        let selected = split_balanced(text, 16384, &[1..=4, 8..=11]);
        assert_eq!(selected.len(), 2);
        assert!(selected.iter().all(|part| part.ends_scene));
        assert_eq!(selected[0].passages.last().unwrap().paragraph, 4);
        assert_eq!(selected[1].passages.first().unwrap().paragraph, 8);
        let mut terms = BTreeMap::new();
        add_terms(&mut terms, "時間と空間が交差する");
        assert!(terms.contains_key("時間"));
        assert!(starts_scene("• • •"));
        assert!(!starts_scene("— Обычная реплика."));
    }

    #[test]
    fn balances_parts_without_turning_size_cuts_into_scene_endings() {
        let first = (0..11).map(|n| format!("Абзац {n}. {}", "текст ".repeat(12)))
            .collect::<Vec<_>>().join("\n");
        let body = format!("{first}\n***\nНовая сцена.");
        let parts = split_balanced(&body, 1300, &[]);
        let targets = |part: &ScenePart<'_>| {
            part.passages.iter().filter(|line| line.mode == "target").count()
        };
        assert_eq!(parts.len(), 3);
        assert!((4..=7).contains(&targets(&parts[0])));
        assert_eq!(targets(&parts[0]) + targets(&parts[1]), 11);
        assert_eq!(parts[0].scene, parts[1].scene);
        assert!(!parts[0].ends_scene);
        assert!(parts[1].continues_scene && parts[1].ends_scene);
        assert_ne!(parts[1].scene, parts[2].scene);
        assert_eq!(targets(&parts[2]), 2);
    }

    #[test]
    fn keeps_separate_chapter_ranges_apart_and_uses_original_coordinates() {
        let text = "Глава 1\nПервая сцена.\nГлава 2\nПропущенная сцена.\nГлава 3\nПоследняя сцена.";
        let parts = split(text, 1024, &[1..=2, 5..=6]);
        assert_eq!(parts.len(), 2);
        let numbers: Vec<_> = parts
            .iter()
            .flat_map(|part| &part.passages)
            .map(|line| (line.paragraph, line.mode))
            .collect();
        assert_eq!(
            numbers,
            vec![(1, "target"), (2, "target"), (5, "target"), (6, "target")]
        );
    }

    #[test]
    fn sorts_and_combines_overlapping_ranges_without_crossing_gaps() {
        let parts = split(
            "First.\nSecond.\nThird.\nFourth.\nFifth.\nSixth.\nSeventh.",
            1024,
            &[7..=7, 3..=4, 1..=1, 4..=4],
        );
        let paragraphs: Vec<Vec<_>> = parts
            .iter()
            .map(|part| {
                assert!(part.ends_scene);
                assert!(part.passages.iter().all(|passage| passage.mode == "target"));
                part.passages
                    .iter()
                    .map(|passage| passage.paragraph)
                    .collect()
            })
            .collect();
        assert_eq!(paragraphs, [vec![1], vec![3, 4], vec![7]]);
    }

    #[test]
    fn semantic_split_prefers_the_topic_change_after_the_first_half() {
        let texts = [
            "Анна хранит архив и проверяет старую печать на документе.",
            "Анна снова открывает архив, чтобы найти запись о печати.",
            "Совет собирается в зале, Борис начинает голосование по налогам.",
            "Борис завершает голосование совета и объявляет новый налог.",
        ];
        let group: Vec<_> = texts
            .into_iter()
            .enumerate()
            .map(|(index, text)| Passage {
                paragraph: index as u32 + 1,
                text,
                mode: "target",
            })
            .collect();
        assert_eq!(preferred_split(&group, 160), 2);
    }

    #[test]
    fn semantic_split_preserves_coordinates_and_the_same_budget() {
        let body = (1..=30)
            .map(|index| format!("Абзац {index}: Анна обсуждает архив, печать и найденную запись с хранителем библиотеки."))
            .collect::<Vec<_>>()
            .join("\n");
        let parts = split_semantic(&body, 512, &[]);
        assert!(parts.len() > 2);
        for part in &parts {
            let used: usize = part
                .passages
                .iter()
                .filter(|passage| passage.mode == "target")
                .map(|passage| passage.text.len() + 48)
                .sum();
            assert!(used <= 512);
        }
        let paragraphs: Vec<_> = parts
            .iter()
            .flat_map(|part| &part.passages)
            .filter(|passage| passage.mode == "target")
            .map(|passage| passage.paragraph)
            .collect();
        assert_eq!(paragraphs, (1..=30).collect::<Vec<_>>());
    }

    #[test]
    fn advanced_strategies_preserve_coordinates_scope_and_budget() {
        let body = (1..=30)
            .map(|index| format!("Абзац {index}: Анна обсуждает архив, печать и найденную запись с хранителем библиотеки."))
            .collect::<Vec<_>>()
            .join("\n");
        for algorithm in [
            SemanticAlgorithm::DynamicProgramming,
            SemanticAlgorithm::EntityDynamicProgramming,
            SemanticAlgorithm::Ensemble,
        ] {
            let parts = split_semantic_with(&body, 512, &[3..=27], algorithm);
            for part in &parts {
                let used: usize = part
                    .passages
                    .iter()
                    .filter(|passage| passage.mode == "target")
                    .map(|passage| passage.text.len() + 48)
                    .sum();
                assert!(used <= 512);
            }
            let paragraphs: Vec<_> = parts
                .iter()
                .flat_map(|part| &part.passages)
                .filter(|passage| passage.mode == "target")
                .map(|passage| passage.paragraph)
                .collect();
            assert_eq!(paragraphs, (3..=27).collect::<Vec<_>>());
        }
    }

    #[test]
    fn advanced_strategies_recognize_a_clear_topic_change() {
        let body = [
            "Анна хранит архив и проверяет старую печать на документе.",
            "Анна снова открывает архив, чтобы найти запись о печати.",
            "Анна сравнивает архивную печать с предыдущей записью.",
            "Анна завершает проверку архива и сохраняет найденную печать.",
            "Совет собирается в зале, Борис начинает голосование по налогам.",
            "Борис поддерживает голосование совета и обсуждает новый налог.",
            "Борис завершает голосование совета и объявляет новый налог.",
            "Борис записывает решение совета о налогах в протокол.",
        ]
        .join("\n");
        for algorithm in [
            SemanticAlgorithm::DynamicProgramming,
            SemanticAlgorithm::EntityDynamicProgramming,
            SemanticAlgorithm::Ensemble,
        ] {
            let plan = boundary_plan(&body, &[], 420, algorithm);
            assert!(plan.contains(&5), "{algorithm:?}: {plan:?}");
        }
    }

    #[test]
    fn entity_distance_requires_names_and_rewards_continuity() {
        assert_eq!(entity_distance(&["без имён"], &["тоже без них"]), 0.0);
        assert!(entity_distance(&["Анна открывает архив"], &["Борис проводит совет"]) > 0.9);
        assert!(entity_distance(&["Анна открывает архив"], &["Анна проверяет печать"]) < 0.9);
    }
}
