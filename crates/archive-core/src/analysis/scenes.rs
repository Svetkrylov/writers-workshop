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
    for (index, line) in body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .enumerate()
        .filter(|(index, _)| {
            scope.is_empty()
                || scope
                    .iter()
                    .any(|range| range.contains(&(*index as u32 + 1)))
        })
    {
        let paragraph = index as u32 + 1;
        let boundary = previous_paragraph.is_some_and(|previous| previous + 1 < paragraph)
            || starts_scene(line);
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
        has_content |= !boundary;
    }

    groups
        .iter()
        .enumerate()
        .map(|(index, group)| {
            let mut passages = Vec::with_capacity(group.len() + 2);
            if let Some(previous) =
                index
                    .checked_sub(1)
                    .and_then(|i| groups[i].last())
                    .filter(|previous| {
                        group
                            .first()
                            .is_some_and(|first| previous.paragraph + 1 >= first.paragraph)
                    })
            {
                let start = previous
                    .text
                    .ceil_char_boundary(previous.text.len().saturating_sub(480));
                passages.push(Passage {
                    text: &previous.text[start..],
                    mode: "context",
                    ..*previous
                });
            }
            passages.extend_from_slice(group);
            if let Some(next) = groups
                .get(index + 1)
                .and_then(|group| group.first())
                .filter(|next| {
                    group
                        .last()
                        .is_some_and(|last| last.paragraph + 1 >= next.paragraph)
                })
            {
                let end = next.text.floor_char_boundary(next.text.len().min(480));
                passages.push(Passage {
                    text: &next.text[..end],
                    mode: "context",
                    ..*next
                });
            }
            ScenePart {
                passages,
                scene: scenes[index],
                continues_scene: index > 0 && scenes[index - 1] == scenes[index],
                ends_scene: scenes.get(index + 1) != Some(&scenes[index]),
            }
        })
        .collect()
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
}
