use super::{kind, short, Finding, Kind, World};
use crate::analysis::maintenance::name_key;
use std::collections::{BTreeMap, BTreeSet};

#[path = "prose_names.rs"]
mod prose_names;
pub(super) use prose_names::repair_adjacent;

#[path = "reading_names.rs"]
mod reading_names;
pub use reading_names::normalize_reading_names;

struct Name {
    spelling: String,
    words: Vec<String>,
    title: Option<String>,
    existing: bool,
    literal: bool,
    attested: bool,
}

impl Name {
    fn new(spelling: &str, existing: bool, source: &str) -> Self {
        let key = name_key(spelling);
        let mut words = key
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let literal = source.contains(&format!(" {key} "));
        let title = words
            .first()
            .filter(|word| {
                words.len() > 1
                    && matches!(
                        word.as_str(),
                        "капитан"
                            | "командир"
                            | "полковник"
                            | "генерал"
                            | "доктор"
                            | "профессор"
                            | "господин"
                            | "госпожа"
                            | "сэр"
                            | "леди"
                            | "captain"
                            | "doctor"
                            | "бабка"
                            | "бабушка"
                            | "дед"
                            | "дедушка"
                            | "тетя"
                            | "дядя"
                    )
            })
            .map(|word| match word.as_str() {
                "бабка" | "бабушка" => "бабушка".to_owned(),
                "дед" | "дедушка" => "дедушка".to_owned(),
                _ => word.clone(),
            });
        if title.is_some() {
            words.remove(0);
        }
        let attested = literal || words.len() > 1 && name_in_source(&words, source);
        words.sort();
        Self {
            spelling: spelling.into(),
            words,
            title,
            existing,
            literal,
            attested,
        }
    }

    fn formal(&self) -> bool {
        self.words.len() > 1 && self.words.iter().all(|word| word.chars().count() > 1)
    }

    fn equivalent(&self, other: &Self) -> bool {
        self.words == other.words && (self.formal() || self.title == other.title)
    }
}

// Match inflected names only when consecutive components agree in case.
// This excludes phrases such as «Витя Клоуна», where the words have different roles.
fn name_in_source(words: &[String], source: &str) -> bool {
    if !(1..=4).contains(&words.len()) || words.iter().any(|word| word.chars().count() < 3) {
        return false;
    }
    let Some(forms) = words
        .iter()
        .map(|word| {
            let last = word.chars().last()?;
            let (stem, cases): (&str, [&[&str]; 4]) = match last {
                'й' | 'ь' => (
                    word.strip_suffix(last)?,
                    [&["я"], &["ю"], &["ем", "им"], &["е", "и"]],
                ),
                'а' => (
                    word.strip_suffix(last)?,
                    [&["ы", "и", "у"], &["е"], &["ой", "ою"], &["е"]],
                ),
                'я' => (
                    word.strip_suffix(last)?,
                    [&["и", "ю"], &["е", "и"], &["ей", "ею"], &["е", "и"]],
                ),
                'б' | 'в' | 'г' | 'д' | 'ж' | 'з' | 'к' | 'л' | 'м' | 'н' | 'п' | 'р' | 'с'
                | 'т' | 'ф' | 'х' | 'ц' | 'ч' | 'ш' | 'щ' => {
                    let instrumental: &[&str] =
                        if word.ends_with("ов") || word.ends_with("ев") || word.ends_with("ин")
                        {
                            &["ом", "ым"]
                        } else {
                            &["ом"]
                        };
                    (word, [&["а"], &["у"], instrumental, &["е"]])
                }
                _ => return None,
            };
            Some((stem, cases))
        })
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    (0..4).any(|case| {
        let mut phrases = vec![String::new()];
        for (stem, endings) in &forms {
            phrases = phrases
                .into_iter()
                .flat_map(|prefix| {
                    endings[case]
                        .iter()
                        .map(move |end| format!("{prefix} {stem}{end}"))
                })
                .collect();
        }
        phrases.into_iter().any(|phrase| {
            let mut pieces = phrase.split_whitespace().collect::<Vec<_>>();
            (0..pieces.len()).any(|_| {
                let spelling = format!(" {} ", pieces.join(" "));
                pieces.rotate_left(1);
                source.contains(&spelling)
            })
        })
    })
}

// Conventional diminutives propose a full given name. Forms shared by
// multiple common given names still require independent identity evidence.
fn given_name(word: &str) -> &str {
    match word {
        "витя" | "вить" | "витька" | "витенька" | "витек" | "витечка" => {
            "виктор"
        }
        "света" | "светочка" | "светка" => "светлана",
        "маша" | "машенька" | "машка" => "мария",
        "надя" | "наденька" => "надежда",
        "петя" | "петька" | "петенька" => "петр",
        "юля" | "юлечка" | "юленька" | "юлька" => "юлия",
        "таня" | "танечка" | "танька" => "татьяна",
        _ => word,
    }
}

fn shorter_name(short: &Name, full: &Name) -> bool {
    if !full.formal()
        || role_without_name(&full.spelling)
        || short.words.is_empty()
        || short.words.len() > full.words.len()
    {
        return false;
    }
    let mut unmatched = full.words.iter().map(String::as_str).collect::<Vec<_>>();
    for word in short.words.iter().filter(|word| word.chars().count() > 1) {
        let Some(index) = unmatched.iter().position(|candidate| {
            word.as_str() == *candidate || short.words.len() == 1 && given_name(word) == *candidate
        }) else {
            return false;
        };
        unmatched.remove(index);
    }
    // Require a shared name before comparing initials. Each initial must
    // match a different word in the full name.
    if unmatched.len() == full.words.len() {
        return false;
    }
    for initial in short.words.iter().filter(|word| word.chars().count() == 1) {
        let Some(index) = unmatched
            .iter()
            .position(|word| word.starts_with(initial.as_str()))
        else {
            return false;
        };
        unmatched.remove(index);
    }
    true
}

pub(super) fn role_without_name(name: &str) -> bool {
    let key = name_key(name);
    let mut parts = key.split_whitespace();
    let first = parts.next().unwrap_or_default();
    if parts.next().is_none() {
        return narrator_label(first) || matches!(
            first, "персонаж" | "собеседник" | "собеседница" | "соратник" | "соратница"
                | "говорящий" | "говорящая" | "голос" | "unknown"
        );
    }
    matches!(
        first,
        "противник" | "противница" | "враг" | "соперник" | "соперница" | "союзник"
            | "союзница" | "друг" | "подруга" | "сестра" | "брат" | "дочь" | "сын"
            | "мать" | "отец" | "ученик" | "ученица" | "защитник" | "оппонент"
            | "opponent" | "enemy" | "ally" | "friend" | "sister" | "brother"
    )
}

pub(super) fn comic_alias_witness(name: &str, alias: &str, quote: &str) -> bool {
    !role_without_name(name)
        && !role_without_name(alias)
        && (mentions(quote, name) || mentions_inflected(quote, name))
        && (mentions(quote, alias) || mentions_inflected(quote, alias))
        && ["прозвищ", "прозван", "прозвали", "по имени", "называют", "известн", "зовут",
            "также извест", "also known as", "nicknamed", "goes by"]
            .iter()
            .any(|marker| name_key(quote).contains(marker))
}

fn narrator_label(name: &str) -> bool {
    matches!(
        name,
        "я" | "главный герой"
            | "рассказчик"
            | "герой"
            | "i"
            | "narrator"
            | "protagonist"
            | "main character"
    )
}

fn self_introduction(line: &str, name: &Name) -> u8 {
    let key = name_key(&name.spelling);
    let mut words = key.split_whitespace().collect::<Vec<_>>();
    let mut evidence = 0;
    for _ in 0..words.len() {
        let spelling = words.join(" ");
        for marker in ["я, ", "меня зовут ", "мое имя ", "my name is ", "i am "] {
            let prefix = format!("{marker}{spelling}");
            if line.match_indices(&prefix).any(|(start, text)| {
                line[..start]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric())
                    && line[start + text.len()..]
                        .chars()
                        .next()
                        .is_none_or(|c| !c.is_alphanumeric())
            }) {
                // In Russian dialogue, the narrator's own speech can be
                // attributed in the interposed narration of the same line.
                let own_speech = narrates(line)
                    || line.starts_with(['—', '–'])
                        && line.split(" — ").skip(1).step_by(2).any(narrates);
                evidence = evidence.max(if own_speech {
                    3
                } else if marker == "я, " {
                    2
                } else {
                    1
                });
            }
        }
        words.rotate_left(1);
    }
    evidence
}

fn narrates(line: &str) -> bool {
    let narrative = line.split(" — ").next().unwrap_or_default();
    !narrative.starts_with(['—', '–', '-', '«', '"', '“'])
        && name_key(narrative).split_whitespace().any(|word| {
            matches!(
                word,
                "я" | "мне" | "меня" | "мной" | "мой" | "моя" | "мои" | "i" | "me" | "my"
            )
        })
}

pub(super) fn mentions(text: &str, name: &str) -> bool {
    let key = name_key(name);
    !key.is_empty() && format!(" {} ", name_key(text)).contains(&format!(" {key} "))
}

pub(super) fn mentions_inflected(text: &str, name: &str) -> bool {
    let words = name_key(name)
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    name_in_source(&words, &format!(" {} ", name_key(text)))
}

pub(super) fn retain_comic_names(
    rows: &mut Vec<Finding>,
    world: &World,
    dialogue: &[&str],
    scope: &super::AnalysisScope,
) -> usize {
    let source = dialogue.iter().enumerate()
        .filter(|(index, _)| scope.paragraphs.is_empty()
            || scope.paragraphs.iter().any(|range| range.contains(&(*index as u32 + 1))))
        .map(|(_, line)| format!(" {} ", name_key(crate::library::comic_quote_text(line))))
        .collect::<Vec<_>>().join("|");
    let known: BTreeSet<_> = world.records.iter()
        .filter(|record| !record.archived && record.kind == Kind::Character)
        .map(|record| name_key(&record.title)).collect();
    let proposed: BTreeSet<_> = rows
        .iter()
        .filter(|r| !r.drawing && r.kind == "character") // kind is serialized string here
        .map(|r| name_key(&r.name))
        .filter(|key| source.contains(&format!(" {key} ")))
        .collect();
    let known_aliases: BTreeSet<_> = world.records
        .iter()
        .filter(|r| !r.archived && r.kind == Kind::Character)
        .flat_map(|r| r.aliases.iter())
        .map(|a| name_key(a))
        .collect();
    let separate = |key: &str| known.contains(key) || known_aliases.contains(key) || proposed.contains(key);
    let composite = |key: &str| {
        !known.contains(key)
            && !known_aliases.contains(key)
            && key.split_once(" и ").is_some_and(|(left, right)| {
                left != right && separate(left) && separate(right)
            })
    };
    let mut witnesses = BTreeMap::new();
    let mut witnessed = |name: &str| {
        let key = name_key(name);
        if composite(&key) {
            return false;
        }
        *witnesses.entry(key.clone()).or_insert_with(|| {
            if known.contains(&key) {
                return true;
            }
            if role_without_name(name) {
                return false;
            }
            let words: Vec<_> = key.split_whitespace().map(str::to_owned).collect();
            let mixed_script = name.split_whitespace().any(|word| {
                word.chars().any(|c| c.is_ascii_alphabetic())
                    && word.chars().any(|c| ('\u{0400}'..='\u{052f}').contains(&c))
            });
            !mixed_script && (source.contains(&format!(" {key} ")) || name_in_source(&words, &source))
        })
    };
    let before = rows.len();
    rows.retain(|row| row.drawing || kind(&row.kind) != Kind::Character || witnessed(&row.name));
    for row in rows.iter_mut() {
        if !row.drawing && !row.target.is_empty()
            && kind(&row.target_kind) == Kind::Character && !witnessed(&row.target)
        {
            row.target.clear();
            row.relation.clear();
            row.relation_quote = None;
            row.status = "uncertain".into();
        }
    }
    before - rows.len()
}

#[test]
fn keeps_separate_names_instead_of_composite_pair() {
    let tmp = tempfile::tempdir().unwrap();
    let db = crate::storage::Archive::new(tmp.path().into()).unwrap();
    let world = db.world(&db.create("Мир".into(), "".into(), false).unwrap().id).unwrap();
    let mut rows = ["Мирия", "Хелен", "Мирия и Хелен"]
        .into_iter()
        .map(|name| Finding {
            name: name.into(),
            kind: "character".into(),
            ..Default::default()
        })
        .collect::<Vec<_>>();
    let removed = retain_comic_names(
        &mut rows,
        &world,
        &["Мирия и Хелен встретились."],
        &super::AnalysisScope::default(),
    );
    assert_eq!(removed, 1);
    let names: BTreeSet<_> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, BTreeSet::from(["Мирия", "Хелен"]));
}

#[test]
fn maps_vocative_vit_to_shared_formal_name_only() {
    assert_eq!(given_name("вить"), "виктор");
}

// True when an unattested short narrator-like label occurs as the literal
// quote of several independent scoped first-person paragraphs, while no other
// attestation in the text supports keeping it as a separate person.
fn narrator_label_supported(
    name: &Name,
    narrator: &Name,
    names: &BTreeMap<String, Name>,
    rows: &[Finding],
    lines: &[&str],
    scope: &super::AnalysisScope,
) -> bool {
    if name.attested || name.existing || name.title.is_some() {
        return false;
    }
    let short = name_key(&name.spelling);
    if short.is_empty() || short.split_whitespace().count() != 1 {
        return false;
    }
    let narrator_key = name_key(&narrator.spelling);
    if narrator_key.is_empty() || role_without_name(&narrator.spelling) {
        return false;
    }
    let short_len = short.chars().count();
    let prefix = narrator.words.iter().any(|candidate| {
        candidate.as_str() == short
            || given_name(&short) == candidate
            || (short_len >= 3
                && candidate.chars().count() > short_len
                && candidate.starts_with(&short))
    }) || (short_len >= 3
        && narrator.words.iter().any(|candidate| {
            names.values().any(|alias| {
                alias.attested
                    && alias.words.len() == 1
                    && alias.words[0].chars().count() > short_len
                    && alias.words[0].starts_with(&short)
                    && alias.words[0] != short
                    && given_name(&alias.words[0]) == candidate
            })
        }));
    if !prefix {
        return false;
    }
    let mut paragraphs = BTreeSet::new();
    for finding in rows {
        if name_key(&finding.name) != short
            || kind(&finding.kind) != Kind::Character
            || finding.drawing
        {
            continue;
        }
        if !scope.paragraphs.is_empty()
            && !scope.paragraphs.iter().any(|r| r.contains(&finding.p))
        {
            continue;
        }
        let Some(line) = lines.get(finding.p.saturating_sub(1) as usize) else {
            continue;
        };
        if !narrates(line) {
            continue;
        }
        let quote = name_key(&finding.quote);
        if quote.is_empty() || !name_key(line).contains(&quote) {
            continue;
        }
        paragraphs.insert(finding.p);
    }
    paragraphs.len() > 1
}

pub(super) fn reconcile(
    rows: &mut [Finding],
    world: &World,
    lines: &[&str],
    scope: &super::AnalysisScope,
) -> BTreeMap<String, BTreeSet<String>> {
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
    let mut names = BTreeMap::<String, Name>::new();
    let mut catalog_aliases = BTreeMap::<String, BTreeSet<&str>>::new();
    let mut remember = |title: &str, existing: bool| {
        if !title.trim().is_empty() {
            names
                .entry(name_key(title))
                .or_insert_with(|| Name::new(title, existing, &source));
        }
    };
    for card in world
        .records
        .iter()
        .filter(|r| !r.archived && r.kind == Kind::Character)
    {
        remember(&card.title, true);
        for alias in &card.aliases {
            catalog_aliases
                .entry(name_key(alias))
                .or_default()
                .insert(&card.title);
        }
    }
    for f in rows.iter() {
        if kind(&f.kind) == Kind::Character {
            remember(&f.name, false);
        }
        if kind(&f.target_kind) == Kind::Character {
            remember(&f.target, false);
        }
    }
    let rank = |candidate: &Name| {
        (
            candidate.existing,
            candidate.literal,
            candidate.attested,
            candidate.title.is_none(),
            candidate.spelling.chars().count(),
        )
    };
    let mut canonical = BTreeMap::<&str, &Name>::new();
    for (key, name) in &names {
        let mut existing = names
            .values()
            .filter(|candidate| candidate.existing && name.equivalent(candidate));
        let ambiguous = existing.next().is_some() && existing.next().is_some();
        let representative = names
            .values()
            .filter(|candidate| name.equivalent(candidate))
            .max_by_key(|candidate| rank(candidate))
            .unwrap_or(name);
        canonical.insert(key, if ambiguous { name } else { representative });
    }
    let full = canonical
        .values()
        .copied()
        .filter(|candidate| candidate.formal() && (candidate.attested || candidate.existing))
        .map(|name| (name.spelling.as_str(), name))
        .collect::<BTreeMap<_, _>>();
    let folded = lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            if scope.paragraphs.is_empty()
                || scope
                    .paragraphs
                    .iter()
                    .any(|r| r.contains(&(index as u32 + 1)))
            {
                line.to_lowercase().replace('ё', "е")
            } else {
                String::new()
            }
        })
        .collect::<Vec<_>>();
    // Comic dialogue may change speaker between two balloons in one frame.
    // A series-wide narrator is therefore not a usable identity shortcut.
    let comic = lines.iter().any(|line| crate::library::is_comic_frame(line));
    let narrators = full
        .values()
        .copied()
        .filter(|_| !comic)
        .filter_map(|name| {
            let evidence = folded
                .iter()
                .map(|line| self_introduction(line, name))
                .max()?;
            (evidence > 0).then_some((name, evidence))
        })
        .collect::<Vec<_>>();
    let strongest = narrators
        .iter()
        .map(|(_, evidence)| *evidence)
        .max()
        .unwrap_or_default();
    let strongest_candidates = narrators
        .iter()
        .filter(|(_, evidence)| *evidence == strongest)
        .map(|(name, _)| *name)
        .collect::<Vec<_>>();
    let mut narrator = (strongest_candidates.len() == 1).then(|| strongest_candidates[0]);
    if narrator.is_none() && strongest > 0 {
        let undominated = strongest_candidates
            .iter()
            .copied()
            .filter(|candidate| {
                !strongest_candidates.iter().any(|other| {
                    candidate.spelling != other.spelling
                        && other.spelling.chars().count()
                            > candidate.spelling.chars().count()
                        && shorter_name(candidate, other)
                })
            })
            .collect::<Vec<_>>();
        if undominated.len() == 1 {
            narrator = Some(undominated[0]);
        }
    }

    let narrator_labels: BTreeSet<&str> = match narrator {
        Some(narrator) => names
            .iter()
            .filter(|(_, name)| narrator_label_supported(name, narrator, &names, rows, lines, scope))
            .map(|(key, _)| key.as_str())
            .collect(),
        None => BTreeSet::new(),
    };

    let resolve = |original: &str, p: u32| -> Option<&str> {
        let key = name_key(original);
        let original = names.get(&key)?;
        if original.existing {
            return Some(&original.spelling);
        }
        if narrator_labels.contains(key.as_str()) {
            return narrator.map(|n| n.spelling.as_str());
        }
        if let Some(known) = catalog_aliases.get(&key) {
            return (known.len() == 1).then(|| *known.first().unwrap());
        }
        let name = *canonical.get(key.as_str())?;
        if narrator_label(&key) {
            let narrator = narrator?;
            let index = p.saturating_sub(1) as usize;
            let line = lines.get(index)?;
            return (narrates(line)
                || folded
                    .get(index)
                    .is_some_and(|line| self_introduction(line, narrator) > 0)
                || key != "я"
                    && key != "i"
                    && !line.starts_with(['—', '–', '-', '«', '"', '“'])
                    && (index
                        .checked_sub(1)
                        .and_then(|i| lines.get(i))
                        .is_some_and(|s| narrates(s))
                        || lines.get(index + 1).is_some_and(|s| narrates(s))))
            .then_some(&narrator.spelling);
        }
        let mut candidates = full
            .values()
            .copied()
            .filter(|candidate| shorter_name(name, candidate))
            .collect::<Vec<_>>();
        let all = candidates.clone();
        candidates.retain(|candidate| {
            candidate.existing
                || !all.iter().any(|longer| {
                    longer.words.len() > candidate.words.len() && shorter_name(candidate, longer)
                })
        });
        if candidates.is_empty() && name.words.len() == 1 && name.title.is_none() {
            // Short forms can attach to a titled character if the source
            // supplies one such title. Competing titles remain separate.
            candidates = canonical
                .values()
                .copied()
                .filter(|candidate| {
                    candidate.words == name.words && candidate.title.is_some() && candidate.literal
                })
                .map(|candidate| (candidate.spelling.as_str(), candidate))
                .collect::<BTreeMap<_, _>>()
                .into_values()
                .collect();
        }
        Some(match candidates.as_slice() {
            [candidate] => &candidate.spelling,
            _ => &name.spelling,
        })
    };
    let mut aliases = BTreeMap::<String, BTreeSet<String>>::new();
    let mut record_alias = |original: &str, canonical: &str| {
        let key = name_key(original);
        if !narrator_label(&key)
            && key != name_key(canonical)
            && !(names
                .get(&key)
                .is_some_and(|name| !name.attested && name.words.len() == 1))
            && source.contains(&format!(" {key} "))
        {
            aliases
                .entry(name_key(canonical))
                .or_default()
                .insert(short(original, 120));
        }
    };
    for f in rows.iter_mut() {
        if kind(&f.kind) == Kind::Character {
            if let Some(title) = resolve(&f.name, f.p).filter(|title| *title != f.name) {
                record_alias(&f.name, title);
                if !narrator_label(&name_key(&f.name))
                    && source.contains(&format!(" {} ", name_key(&f.name)))
                    && mentions(&f.quote, &f.name)
                {
                    f.alias = short(&f.name, 120);
                }
                f.name = title.to_owned();
            }
        }
        if kind(&f.target_kind) == Kind::Character {
            if let Some(title) = resolve(&f.target, f.p) {
                if f.status() == super::ClaimStatus::Stated {
                    record_alias(&f.target, title);
                }
                f.target = title.to_owned();
            }
        }
    }
    aliases
}
