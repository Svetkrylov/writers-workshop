use serde::Serialize;
use std::collections::BTreeMap;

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

pub(super) fn split(body: &str, budget: usize) -> Vec<ScenePart<'_>> {
    let mut groups = vec![Vec::new()];
    let mut scene = 1;
    let mut scenes = vec![scene];
    let mut used = 0;
    let mut has_content = false;
    for (index, line) in body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .enumerate()
    {
        let boundary = starts_scene(line);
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
                paragraph: index as u32 + 1,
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
            if let Some(previous) = index.checked_sub(1).and_then(|i| groups[i].last()) {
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
            if let Some(next) = groups.get(index + 1).and_then(|group| group.first()) {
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

pub(super) fn chapter_heading(text: &str) -> Option<u32> {
    let heading = text.trim_matches(|c: char| matches!(c, '#' | '*' | '_' | ' '));
    let lowercase = heading.to_lowercase();
    let rest = lowercase
        .strip_prefix("глава ")
        .or_else(|| lowercase.strip_prefix("chapter "))?
        .trim_start();
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let chapter: u32 = rest[..digits].parse().ok()?;
    let after = rest[digits..].trim_start();
    (chapter > 0 && (after.is_empty() || after.starts_with(['.', ':', '-', '—', '–', '·'])))
        .then_some(chapter)
}

pub(super) fn chapter_headings(body: &str) -> BTreeMap<u32, u32> {
    let headings: BTreeMap<_, _> = body
        .lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
        .filter_map(|(idx, line)| Some((idx as u32 + 1, chapter_heading(line.trim())?)))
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
