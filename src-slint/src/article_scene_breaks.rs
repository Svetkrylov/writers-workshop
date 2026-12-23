use std::collections::{HashMap, HashSet};

use super::{ArticleProposal, Scene};

pub(super) fn annotate(
    scenes: &[Scene],
    proposal: &ArticleProposal,
) -> HashMap<(usize, u32), Vec<(String, String)>> {
    let names = name_forms(proposal);
    let mut result: HashMap<(usize, u32), Vec<(String, String)>> = HashMap::new();
    for (scene_idx, scene) in scenes.iter().enumerate() {
        for frame in scene.frames.iter() {
            let hints = hints_for_pairs(&frame.text, &names);
            if !hints.is_empty() {
                result.insert((scene_idx + 1, frame.n), hints);
            }
        }
    }
    result
}

pub(super) fn apply_candidate_breaks(
    picked: &mut [super::Candidate],
    scenes: &[Scene],
    map: &HashMap<(usize, u32), Vec<(String, String)>>,
) {
    for c in picked.iter_mut() {
        let mut pairs: Vec<(String, String)> = Vec::new();
        for f in super::cited(c, scenes) {
            if let Some(found) = map.get(&(c.scene, f.n)) {
                pairs.extend(found.iter().cloned());
            }
        }
        if pairs.is_empty() {
            continue;
        }
        let mut out = String::with_capacity(c.text.len());
        let chars: Vec<(usize, char)> = c.text.char_indices().collect();
        let boundaries: Vec<(usize, usize)> = {
            let mut v = Vec::new();
            let mut start = 0usize;
            for &(idx, ch) in chars.iter() {
                if !ch.is_alphabetic() {
                    if start < idx {
                        v.push((start, idx));
                    }
                    start = idx + ch.len_utf8();
                }
            }
            if start < c.text.len() {
                v.push((start, c.text.len()));
            }
            v
        };
        let mut cursor = 0usize;
        for (s, e) in boundaries {
            out.push_str(&c.text[cursor..s]);
            let word = &c.text[s..e];
            let mut replaced = false;
            let mut first = word.chars();
            if first.next().is_some_and(|ch| ch.is_uppercase()) {
                let lower = word.to_lowercase();
                let mut distinct: Option<&str> = None;
                let mut ambiguous = false;
                for (first_part, second_part) in pairs.iter() {
                    if *first_part == lower {
                        match distinct {
                            None => distinct = Some(second_part.as_str()),
                            Some(existing) if existing != second_part => {
                                ambiguous = true;
                                break;
                            }
                            _ => {}
                        }
                    }
                }
                if !ambiguous {
                    if let Some(second_part) = distinct {
                        out.push_str(second_part);
                        replaced = true;
                    }
                }
            }
            if !replaced {
                out.push_str(word);
            }
            cursor = e;
        }
        out.push_str(&c.text[cursor..]);
        c.text = out;
    }
}

fn name_forms(proposal: &ArticleProposal) -> HashMap<String, String> {
    let mut forms = HashMap::new();
    for section in proposal.sections.iter() {
        for statement in section.statements.iter() {
            for word in statement.text.split(|c: char| !c.is_alphabetic()) {
                let count = word.chars().count();
                if !(4..=40).contains(&count) {
                    continue;
                }
                let mut chars = word.chars();
                let first_upper = chars.next().is_some_and(|c| c.is_uppercase());
                if first_upper && chars.all(|c| c.is_lowercase()) {
                    forms
                        .entry(word.to_lowercase())
                        .or_insert_with(|| word.to_string());
                }
            }
        }
    }
    forms
}

#[cfg(test)]
fn hints_for(text: &str, names: &HashMap<String, String>) -> Vec<String> {
    hints_for_pairs(text, names)
        .into_iter()
        .map(|(_, hint)| hint)
        .collect()
}

fn hints_for_pairs(text: &str, names: &HashMap<String, String>) -> Vec<(String, String)> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut used = HashSet::new();
    let mut hints = Vec::new();
    for i in 0..tokens.len() {
        let Some(first) = token_part(tokens[i], 2, true) else {
            continue;
        };
        let mut j = i + 1;
        if tokens
            .get(j)
            .and_then(|t| token_part(t, 2, true))
            .is_some_and(|p| p.to_lowercase() == first.to_lowercase())
        {
            j += 1;
        }
        let Some(second) = tokens.get(j).and_then(|t| token_part(t, 3, false)) else {
            continue;
        };
        let second_lower = second.to_lowercase();
        if names.contains_key(&second_lower) {
            continue;
        }
        let glued = format!("{}{}", first.to_lowercase(), second_lower);
        let Some(canonical) = names.get(&glued) else {
            continue;
        };
        if used.insert(glued) {
            hints.push((second_lower, canonical.clone()));
        }
        if hints.len() >= 3 {
            break;
        }
    }
    hints
}

fn token_part(token: &str, min: usize, dash: bool) -> Option<&str> {
    let core = if dash {
        token.strip_suffix('-')?
    } else {
        token.trim_end_matches(['.', ',', ';', ':', '!', '?', '»', '…'])
    };
    (core.chars().count() >= min && core.chars().all(|c| c.is_alphabetic())).then_some(core)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> HashMap<String, String> {
        HashMap::from([("валентина".to_string(), "Валентина".to_string())])
    }

    #[test]
    fn finds_with_and_without_repeat() {
        assert_eq!(hints_for("ВАЛ- ЕНТИНА пришла", &names()).len(), 1);
        assert_eq!(hints_for("Вал- Вал- ентина", &names()).len(), 1);
    }

    #[test]
    fn ignores_false_and_spaced_dash() {
        assert!(hints_for("ВАЛ- ЕНТ", &names()).is_empty());
        assert!(hints_for("ВАЛ - ЕНТИНА", &names()).is_empty());
        assert!(hints_for("СУПЕРВАЛ- ЕНТИНА", &names()).is_empty());
        assert!(hints_for("В- АЛЕНТИНА", &names()).is_empty());
        assert!(hints_for("ВАЛ- ЕНТИНА42", &names()).is_empty());
        assert!(hints_for("ВАЛЕНТИ- НА", &names()).is_empty());
    }

    #[test]
    fn deduplicates() {
        let one = hints_for("ВАЛ- ЕНТИНА ВАЛ- ЕНТИНА", &names());
        assert_eq!(one.len(), 1);
    }

    #[test]
    fn returns_second_part_and_hint_pairs() {
        let pairs = hints_for_pairs("Вал- Вал- ентина пришла", &names());
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].0, "ентина");
        assert!(pairs[0].1.contains("Валентина"));
    }

    #[test]
    fn ignores_ambiguous_second_part() {
        let both = HashMap::from([
            ("ентина".to_string(), "Ентина".to_string()),
            ("валентина".to_string(), "Валентина".to_string()),
        ]);
        assert!(hints_for_pairs("Вал- ентина", &both).is_empty());
        assert!(hints_for_pairs("[Чтение переноса: ЕНТИНА → Валентина]", &both).is_empty());
    }

    #[test]
    fn apply_breaks_replaces_whole_words_only() {
        let mut picked = vec![super::super::Candidate {
            scene: 1,
            anchor: 1,
            refs: vec![2],
            text: "Лира, Ентина и Ентинава.".into(),
        }];
        let scenes = vec![Scene {
            source: "a".into(),
            episode: "b".into(),
            frames: vec![super::super::Frame {
                n: 2,
                page: 1,
                text: "Вал- ентина".into(),
                anchor: false,
            }],
        }];
        let map = HashMap::from([(
            (1usize, 2u32),
            vec![("ентина".to_string(), "Валентина".to_string())],
        )]);
        apply_candidate_breaks(&mut picked, &scenes, &map);
        assert_eq!(picked[0].text, "Лира, Валентина и Ентинава.");
        assert_eq!(scenes[0].frames[0].text, "Вал- ентина");
    }
}
