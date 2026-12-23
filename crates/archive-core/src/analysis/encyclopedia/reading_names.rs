use super::*;

fn is_letter(c: char) -> bool {
    c.is_alphabetic()
}

fn words(text: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut spans = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in text.char_indices() {
        if is_letter(c) {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            spans.push((s, i));
        }
    }
    if let Some(s) = start {
        spans.push((s, text.len()));
    }
    spans.into_iter()
}

fn quoted_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut open: Option<(usize, char)> = None;
    for (i, c) in text.char_indices() {
        let close = match (open.map(|(_, o)| o), c) {
            (Some('«'), '»') | (Some('"'), '"') | (Some('„'), '“') | (Some('“'), '”') => {
                Some(c)
            }
            _ => None,
        };
        if close.is_some() {
            if let Some((s, _)) = open.take() {
                ranges.push((s, i + c.len_utf8()));
            }
        } else if matches!(c, '«' | '"' | '„' | '“') {
            open = Some((i, c));
        }
    }
    if let Some((s, _)) = open {
        ranges.push((s, text.len()));
    }
    ranges
}

pub fn normalize_reading_names(
    draft: &mut crate::analysis::article_synthesis::ArticleProposal,
    aliases: &[String],
    world: &crate::model::World,
    sources: &[String],
) {
    use std::collections::BTreeSet;

    let mut shorts: BTreeSet<String> = aliases
        .iter()
        .map(|a| a.trim().to_lowercase())
        .filter(|a| !a.is_empty() && given_name(a.as_str()) != a.as_str())
        .collect();
    if shorts.len() < 2 {
        return;
    }

    let mut corpus: BTreeSet<String> = sources
        .iter()
        .flat_map(|src| src.split(|c: char| !c.is_alphabetic()))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    shorts.retain(|a| corpus.contains(a));

    let names: Vec<&str> = draft
        .title
        .split_whitespace()
        .filter(|w| {
            let low = w.to_lowercase();
            corpus.contains(&low)
                && shorts
                    .iter()
                    .filter(|a| given_name(a.as_str()) == low.as_str())
                    .count()
                    >= 2
        })
        .collect();
    let [full] = names.as_slice() else {
        return;
    };
    let full_lower = full.to_lowercase();
    shorts.retain(|a| given_name(a.as_str()) == full_lower.as_str());

    for rec in &world.records {
        if rec.kind != crate::model::Kind::Character {
            continue;
        }
        let conflict = std::iter::once(&rec.title)
            .chain(rec.aliases.iter())
            .flat_map(|t| t.split(|c: char| !c.is_alphabetic()))
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .any(|word| word == full_lower || shorts.contains(&word));
        if conflict {
            if !rec.archived && rec.id != draft.record_id {
                return;
            }
        }
        for word in std::iter::once(&rec.title)
            .chain(rec.aliases.iter())
            .flat_map(|t| t.split(|c: char| !c.is_alphabetic()))
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
        {
            corpus.insert(word);
        }
    }

    for section in &mut draft.sections {
        for st in &mut section.statements {
            fix_text(&mut st.text, full, &shorts, &corpus);
        }
    }
}

fn fix_text(text: &mut String, full: &str, shorts: &BTreeSet<String>, blocked: &BTreeSet<String>) {
    let ranges = quoted_ranges(text);
    let spans: Vec<(usize, usize)> = words(text).collect();
    for (s, e) in spans.into_iter().rev() {
        if ranges.iter().any(|(rs, re)| s >= *rs && e <= *re) {
            continue;
        }
        let before = text[..s].chars().next_back();
        let after = text[e..].chars().next();
        if before.map_or(false, |c| c == '-' || c.is_numeric())
            || after.map_or(false, |c| c == '-' || c.is_numeric())
        {
            continue;
        }
        let w: &str = &text[s..e];
        let low = w.to_lowercase();
        let mut chars = w.chars();
        let first = match chars.next() {
            Some(c) => c,
            None => continue,
        };
        if !first.is_uppercase() {
            continue;
        }
        if s + first.len_utf8() > e {
            continue;
        }
        let rest: &str = &text[s + first.len_utf8()..e];
        if !rest.chars().all(|c| c.is_lowercase()) {
            continue;
        }
        if low.chars().count() < 3 {
            continue;
        }
        if blocked.contains(&low) {
            continue;
        }
        if given_name(&low) != low.as_str() {
            continue;
        }
        let matches: usize = shorts
            .iter()
            .filter(|cand| cand.len() > low.len() && cand.starts_with(low.as_str()))
            .count();
        if matches < 2 {
            continue;
        }
        text.replace_range(s..e, full);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short_set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn replaces_uppercase_diminutive_outside_quotes_and_skips_protected_forms() {
        let mut text = String::from("Вит пришёл, а «Вит» и Вит-2, Вит3, вит, Вите остались.");
        let shorts = short_set(&["витя", "вить", "витенька"]);
        let blocked = BTreeSet::new();

        fix_text(&mut text, "Виктор", &shorts, &blocked);

        assert_eq!(
            text,
            "Виктор пришёл, а «Вит» и Вит-2, Вит3, вит, Вите остались."
        );
    }

    #[test]
    fn leaves_text_unchanged_when_diminutive_is_blocked() {
        let mut text = String::from("Вит пришёл.");
        let shorts = short_set(&["витя", "вить", "витенька"]);
        let blocked = short_set(&["вит"]);

        fix_text(&mut text, "Виктор", &shorts, &blocked);

        assert_eq!(text, "Вит пришёл.");
    }

    #[test]
    fn leaves_text_unchanged_when_too_few_confirmed_diminutives() {
        let mut text = String::from("Вит пришёл.");
        let shorts = short_set(&["витя"]);
        let blocked = BTreeSet::new();

        fix_text(&mut text, "Виктор", &shorts, &blocked);

        assert_eq!(text, "Вит пришёл.");
    }

    #[test]
    fn replaces_all_eligible_occurrences_in_one_pass() {
        let mut text = String::from("Вит сказал: Вит, «Вит» и вит.");
        let shorts = short_set(&["витя", "вить", "витенька"]);
        let blocked = BTreeSet::new();

        fix_text(&mut text, "Виктор", &shorts, &blocked);

        assert_eq!(text, "Виктор сказал: Виктор, «Вит» и вит.");
    }
}
