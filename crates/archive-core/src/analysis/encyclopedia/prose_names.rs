use super::*;
pub(in super::super) fn repair_adjacent(
    rows: &mut [Finding],
    world: &World,
    lines: &[&str],
    scope: &super::super::AnalysisScope,
    aliases: &BTreeMap<String, BTreeSet<String>>,
) {
    let source = lines
        .iter()
        .enumerate()
        .filter(|(index, _)| {
            scope.paragraphs.is_empty()
                || scope
                    .paragraphs
                    .iter()
                    .any(|r| r.contains(&(*index as u32 + 1)))
        })
        .map(|(_, line)| format!(" {} ", name_key(line)))
        .collect::<Vec<_>>()
        .join("|");
    let mut names = BTreeMap::<String, String>::new();
    for f in rows.iter() {
        for (title, k) in [(&f.name, &f.kind), (&f.target, &f.target_kind)] {
            if kind(k) == Kind::Character && !title.trim().is_empty() {
                names
                    .entry(name_key(title))
                    .or_insert_with(|| title.clone());
            }
        }
    }
    let mut protected = BTreeSet::<String>::new();
    for record in world
        .records
        .iter()
        .filter(|r| !r.archived && r.kind == Kind::Character)
    {
        protected.insert(name_key(&record.title));
        for alias in &record.aliases {
            protected.insert(name_key(alias));
        }
    }
    let fixes: Vec<(String, String, String)> = names
        .values()
        .filter_map(|title| adjacent_fix(title, &names, aliases, &protected, &source))
        .collect();
    if fixes.is_empty() {
        return;
    }
    for f in rows.iter_mut() {
        for (old, owner, first) in &fixes {
            if kind(&f.kind) == Kind::Character && f.name == *old {
                f.name = owner.clone();
            }
            if kind(&f.target_kind) == Kind::Character && f.target == *old {
                f.target = owner.clone();
            }
            if f.alias == *old {
                f.alias.clear();
            }
            if f.value.contains(old.as_str()) {
                f.value = replace_whole(&f.value, old, first);
            }
        }
    }
}

fn adjacent_fix(
    title: &str,
    names: &BTreeMap<String, String>,
    aliases: &BTreeMap<String, BTreeSet<String>>,
    protected: &BTreeSet<String>,
    source: &str,
) -> Option<(String, String, String)> {
    let key = name_key(title);
    if protected.contains(&key) || role_without_name(title) {
        return None;
    }
    let parts: Vec<&str> = title.split_whitespace().collect();
    if parts.len() != 2 {
        return None;
    }
    let first = parts[0];
    let second = parts[1];
    let ok_part = |part: &str| {
        part.chars().count() >= 3
            && part.chars().all(|c| c.is_alphabetic())
            && part.chars().next().is_some_and(|c| c.is_uppercase())
    };
    if !ok_part(first) || !ok_part(second) {
        return None;
    }
    let a = name_key(first);
    let b = name_key(second);
    if !(a.ends_with('я') || a.ends_with('а'))
        || given_name(&a) == a.as_str()
        || protected.contains(&a)
        || names.contains_key(&a)
        || !names.contains_key(&b)
    {
        return None;
    }
    if !source.contains(&format!(" {b} ")) {
        return None;
    }
    if Name::new(title, false, source).attested {
        return None;
    }
    let witnessed = ["а", "я"].iter().any(|ending| {
        let phrase = format!(" {a} {b}{ending} ");
        source.contains(&phrase) && name_in_source(std::slice::from_ref(&b), &phrase)
    });
    if !witnessed {
        return None;
    }
    let mut owners = aliases
        .iter()
        .filter(|(_, set)| set.iter().any(|alias| name_key(alias) == a));
    let (owner_key, _) = owners.next()?;
    if owners.next().is_some() || owner_key == &b || owner_key == &key {
        return None;
    }
    let owner = names.get(owner_key)?;
    Some((title.to_owned(), owner.clone(), first.to_owned()))
}

fn replace_whole(text: &str, phrase: &str, replacement: &str) -> String {
    if phrase.is_empty() || !text.contains(phrase) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (index, _) in text.match_indices(phrase) {
        let end = index + phrase.len();
        let before = text[..index].chars().next_back();
        let after = text[end..].chars().next();
        let boundary = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        if boundary(before) && boundary(after) {
            out.push_str(&text[cursor..index]);
            out.push_str(replacement);
            cursor = end;
        }
    }
    if cursor == 0 {
        return text.to_owned();
    }
    out.push_str(&text[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::pipeline::AnalysisScope;
    use std::collections::{BTreeMap, BTreeSet};

    fn finding(
        name: &str,
        kind: &str,
        target: &str,
        target_kind: &str,
        value: &str,
        quote: &str,
    ) -> Finding {
        Finding {
            name: name.into(),
            kind: kind.into(),
            target: target.into(),
            target_kind: target_kind.into(),
            value: value.into(),
            quote: quote.into(),
            ..Default::default()
        }
    }

    fn base_rows() -> Vec<Finding> {
        vec![
            finding("Пётр Соколов", "character", "", "", "", ""),
            finding("Гром", "character", "", "", "", ""),
            finding(
                "Петя Гром",
                "character",
                "Гром",
                "character",
                "Петя Гром подошёл, Петя Грома не тронул.",
                "Петя Грома не тронул.",
            ),
            finding("Гром", "character", "Петя Гром", "character", "", ""),
        ]
    }

    fn base_aliases() -> BTreeMap<String, BTreeSet<String>> {
        BTreeMap::from([(
            name_key("Пётр Соколов"),
            BTreeSet::from(["Петя".to_string()]),
        )])
    }

    fn world_with_book() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let db = crate::storage::Archive::new(tmp.path().into()).unwrap();
        db.world(&db.create("Мир".into(), "".into(), false).unwrap().id)
            .unwrap()
    }

    #[test]
    fn repairs_adjacent_gluing_but_keeps_value_quote() {
        let world = world_with_book();
        let mut rows = base_rows();
        let aliases = base_aliases();
        let lines = ["Гром ждал сигнал.", "Петя Грома не тронул."];

        repair_adjacent(
            &mut rows,
            &world,
            &lines,
            &AnalysisScope::default(),
            &aliases,
        );

        assert_eq!(rows[0].name, "Пётр Соколов");
        assert_eq!(rows[1].name, "Гром");
        assert_eq!(rows[2].name, "Пётр Соколов");
        assert_eq!(rows[3].name, "Гром");
        assert_eq!(rows[3].target, "Пётр Соколов");
        assert_eq!(rows[2].value, "Петя подошёл, Петя Грома не тронул.");
        assert_eq!(rows[2].quote, "Петя Грома не тронул.");
    }

    #[test]
    fn refuses_when_third_line_contains_full_name() {
        let world = world_with_book();
        let mut rows = base_rows();
        let aliases = base_aliases();
        let lines = [
            "Гром ждал сигнал.",
            "Петя Грома не тронул.",
            "Петя Гром вошёл.",
        ];

        repair_adjacent(
            &mut rows,
            &world,
            &lines,
            &AnalysisScope::default(),
            &aliases,
        );

        assert_eq!(rows[2].name, "Петя Гром");
        assert_eq!(rows[2].target, "Гром");
        assert_eq!(rows[3].target, "Петя Гром");
    }

    #[test]
    fn refuses_when_declined_form_is_present() {
        let world = world_with_book();
        let mut rows = base_rows();
        let aliases = base_aliases();
        let lines = [
            "Гром ждал сигнал.",
            "Петя Грома не тронул.",
            "Я встретил Петю Грома.",
        ];

        repair_adjacent(
            &mut rows,
            &world,
            &lines,
            &AnalysisScope::default(),
            &aliases,
        );

        assert_eq!(rows[2].name, "Петя Гром");
        assert_eq!(rows[2].target, "Гром");
        assert_eq!(rows[3].target, "Петя Гром");
    }

    #[test]
    fn refuses_when_second_canonical_holder_exists() {
        let world = world_with_book();
        let mut rows = base_rows();
        let mut aliases = base_aliases();
        aliases.insert(name_key("Петя Гром"), BTreeSet::from(["Петя".to_string()]));
        let lines = ["Гром ждал сигнал.", "Петя Грома не тронул."];

        repair_adjacent(
            &mut rows,
            &world,
            &lines,
            &AnalysisScope::default(),
            &aliases,
        );

        assert_eq!(rows[2].name, "Петя Гром");
        assert_eq!(rows[2].target, "Гром");
        assert_eq!(rows[3].target, "Петя Гром");
    }

    #[test]
    fn refuses_when_scope_excludes_lines() {
        let world = world_with_book();
        let mut rows = base_rows();
        let aliases = base_aliases();
        let lines = ["Гром ждал сигнал.", "Петя Грома не тронул."];
        let scope = AnalysisScope {
            paragraphs: vec![1..=1],
            ..Default::default()
        };

        repair_adjacent(&mut rows, &world, &lines, &scope, &aliases);

        assert_eq!(rows[2].name, "Петя Гром");
        assert_eq!(rows[2].target, "Гром");
        assert_eq!(rows[3].target, "Петя Гром");
    }
}
