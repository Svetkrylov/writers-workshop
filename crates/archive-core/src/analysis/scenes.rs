use serde::Serialize;
use std::{collections::BTreeMap, ops::RangeInclusive};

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

pub(super) fn split<'a>(
    body: &'a str,
    budget: usize,
    scope: &[RangeInclusive<u32>],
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
    for (index, line) in body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .enumerate()
    {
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
        let marker = starts_scene(line);
        let boundary =
            previous_paragraph.is_some_and(|previous| previous + 1 < paragraph) || marker;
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
                groups.push(Vec::new());
                scenes.push(scene);
                used = 0;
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

    let mut parts = Vec::with_capacity(groups.len());
    let mut remaining = groups.into_iter().zip(scenes).peekable();
    let mut previous: Option<Passage<'_>> = None;
    let mut previous_scene = None;
    while let Some((group, scene)) = remaining.next() {
        let last = group.last().copied();
        let next_part = remaining.peek();
        let mut passages = Vec::with_capacity(group.len() + 2);
        if let Some(previous) = previous.filter(|previous| {
            group
                .first()
                .is_some_and(|first| previous.paragraph + 1 >= first.paragraph)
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
            .filter(|next| last.is_some_and(|last| last.paragraph + 1 >= next.paragraph))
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

pub(super) fn starts_scene(text: &str) -> bool {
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
}
