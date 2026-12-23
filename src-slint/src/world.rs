use crate::{
    graph_index::GraphIndex, i18n::text, settings::Result, view, App, ArchiveWindow, WikiCategory,
    WikiItem, WikiMeta, WikiSection, WorldLine,
};
use std::collections::HashSet;
use writer_archive_core::{
    analysis::article_synthesis::{ArticleProposal, StatementKind},
    library::{self, Atlas, Cut, Line},
    model::{Kind, Record, World},
    storage::catalog_key,
};

#[path = "wiki_articles.rs"]
mod wiki_articles;
#[path = "article_reading.rs"]
pub(crate) mod article_reading;
pub(crate) use wiki_articles::{PreparedReading, commit_reading, persist_wiki_article, prepare_reading};

const INDEX_PAGE_SIZE: usize = 24;

/// Minimal, already-scoped seed passed from the app shell to the article
/// synthesis workflow. It carries only the selected record's title, the usable
/// evidence excerpts with their citations, and nothing UI-related.
///
/// `citations` tuples are `(id, source_id, paragraph)` where `id` matches one of
/// the `evidence` entries.
pub(crate) type WikiCitation = (String, String, u32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WikiDraftSeed {
    pub project_id: String,
    pub record_id: String,
    pub title: String,
    pub names: Vec<String>,
    pub scan_sources: Vec<String>,
    pub evidence: Vec<crate::world_model::ArticleEvidence>,
    pub citations: Vec<WikiCitation>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use writer_archive_core::model::{Record, World};

    #[test]
    fn reading_dossier_accepts_only_raw_direct_standalone_statements() {
        use super::article_reading::{Paragraph, Reading};
        use writer_archive_core::analysis::article_synthesis::{
            ArticleProposal, ArticleSection, ArticleStatement, StatementKind,
        };

        let record: Record = serde_json::from_value(serde_json::json!({
            "id": "c1",
            "kind": "character",
            "title": "Герой",
            "summary": "",
            "aliases": ["Хранитель", "", "Герой", "Хранитель", "Старец", "Беглец", "Странник", "Страж", "Пилот"],
            "tags": [],
            "properties": {},
            "timing": {"label": "", "year": null},
            "sourceId": null,
            "sourceParagraph": null,
            "archived": false
        }))
        .unwrap();

        let statements = vec![
            // 1: inference in topic 0 — must be skipped
            ArticleStatement {
                kind: StatementKind::Inference,
                text: "Он вывел колонию из гибели и стал правителем.".into(),
                cited_fact_ids: vec![],
            },
            // 2: pronouns in topic 0 — must be skipped
            ArticleStatement {
                kind: StatementKind::Direct,
                text: "Он был капитаном пограничного корабля.".into(),
                cited_fact_ids: vec![],
            },
            // 3: good topic 0 statement
            ArticleStatement {
                kind: StatementKind::Direct,
                text: "Герой служит капитаном пограничного корабля Тихого флота.".into(),
                cited_fact_ids: vec![],
            },
            // 4: topic 1, ignored by compact reading dossier
            ArticleStatement {
                kind: StatementKind::Direct,
                text: "Герой родился в приграничной колонии.".into(),
                cited_fact_ids: vec![],
            },
            // 5: topic 2, under review — must be excluded
            ArticleStatement {
                kind: StatementKind::Direct,
                text: "Герой носит серый плащ без нашивок.".into(),
                cited_fact_ids: vec![],
            },
            // 6: topic 3, good
            ArticleStatement {
                kind: StatementKind::Direct,
                text: "Герой всегда говорит прямо и держит данное слово.".into(),
                cited_fact_ids: vec![],
            },
            // 7: topic 4, too long (over 120 chars) — must be skipped
            ArticleStatement {
                kind: StatementKind::Direct,
                text: format!("Герой способен {}.", "вести корабль через бурю и тьму".chars().cycle().take(150).collect::<String>()),
                cited_fact_ids: vec![],
            },
            // 8: topic 5 without any known name — must be skipped
            ArticleStatement {
                kind: StatementKind::Direct,
                text: "Никогда не покидает рубку механика.".into(),
                cited_fact_ids: vec![],
            },
        ];

        let proposal = ArticleProposal {
            record_id: "c1".into(),
            title: "Герой".into(),
            sections: vec![ArticleSection {
                heading: "Черновик".into(),
                statements,
            }],
        };

        // paragraph 1 -> topic 0, unit 1 (index 0)
        // paragraph 2 -> topic 0, unit 2 (index 1)
        // paragraph 3 -> topic 0, unit 3 (index 2)
        // paragraph 4 -> topic 1, unit 4 (index 3)
        // paragraph 5 -> topic 2, unit 5 (index 4)
        // paragraph 6 -> topic 3, unit 6 (index 5)
        // paragraph 7 -> topic 4, unit 7 (index 6)
        // paragraph 8 -> topic 5, unit 8 (index 7)
        let reading = Reading {
            paragraphs: vec![
                Paragraph { topic: 0, units: vec![1], text: String::new() },
                Paragraph { topic: 0, units: vec![2], text: String::new() },
                Paragraph { topic: 0, units: vec![3], text: String::new() },
                Paragraph { topic: 1, units: vec![4], text: String::new() },
                Paragraph { topic: 2, units: vec![5], text: String::new() },
                Paragraph { topic: 3, units: vec![6], text: String::new() },
                Paragraph { topic: 4, units: vec![7], text: String::new() },
                Paragraph { topic: 5, units: vec![8], text: String::new() },
            ],
            review: vec![5],
            overview: vec![],
            prose: vec![],
        };

        let rows = reading_dossier(&record, &proposal, &reading);

        // header
        assert_eq!(rows[0].label, "Герой");
        assert_eq!(rows[0].value, "");

        // aliases: deduped, distinct from title, capped at 6
        let aliases_row = rows.iter().find(|m| m.label == "Другие имена").expect("aliases row");
        let alias_count = aliases_row.value.split('·').count();
        assert!(alias_count <= 6, "too many aliases: {}", aliases_row.value);
        assert!(!aliases_row.value.contains("Герой"));

        // Главное must use unit 3 (first standalone direct), not inference and not pronoun
        let main = rows.iter().find(|m| m.label == "Главное").expect("Главное row");
        assert_eq!(main.value, "Герой служит капитаном пограничного корабля Тихого флота.");

        // Внешность is under review -> skipped
        assert!(rows.iter().all(|m| m.label != "Внешность"));

        // Характер и цели present
        let character = rows.iter().find(|m| m.label == "Характер и цели").expect("Характер row");
        assert_eq!(character.value, "Герой всегда говорит прямо и держит данное слово.");

        // Способности: only statement is too long -> skipped
        assert!(rows.iter().all(|m| m.label != "Способности"));

        // Ограничения: no known name in statement -> skipped
        assert!(rows.iter().all(|m| m.label != "Ограничения"));

        // no unrelated category or invented roles
        assert!(rows.iter().all(|m| m.label != "Подкатегория"));
        assert!(rows.iter().all(|m| m.label != "Принадлежность"));
    }

    #[test]
    fn character_dossier_suppresses_unscoped_early_cut() {
        let w = World {
            project: writer_archive_core::model::Project {
                id: "p".into(),
                name: "P".into(),
                description: String::new(),
                sample: false,
            },
            records: vec![],
            relations: vec![],
            sources: vec![],
            subcategories: vec![],
            tags: vec![],
            custom_record_types: vec![],
        };
        let r: Record = serde_json::from_value(serde_json::json!({
            "id": "c",
            "kind": "character",
            "title": "Герой",
            "summary": "",
            "aliases": [],
            "tags": [],
            "properties": {"Ранг": "Капитан", "Статус": "На службе"},
            "timing": {"label": "", "year": null},
            "sourceId": null,
            "sourceParagraph": null,
            "archived": false
        }))
        .unwrap();
        let rows = character_dossier(&w, &r, Cut { year: Some(100), ..Default::default() }, false);
        assert!(rows.iter().all(|m| m.label != text("Ранг")));
        assert!(rows.iter().all(|m| m.label != text("Статус")));
    }

    #[test]
    fn character_dossier_avoids_duplicate_header_subcategory_and_repeated_origin() {
        let w = World {
            project: writer_archive_core::model::Project {
                id: "p".into(),
                name: "P".into(),
                description: String::new(),
                sample: false,
            },
            records: vec![],
            relations: vec![],
            sources: vec![],
            subcategories: vec![writer_archive_core::model::Subcategory {
                id: "catalog-character".into(),
                kind: Kind::Character,
                name: "Персона́ж".into(),
                custom_type_id: None,
            }],
            tags: vec![],
            custom_record_types: vec![],
        };
        let mut r: Record = serde_json::from_value(serde_json::json!({
            "id": "c",
            "kind": "character",
            "title": "Алиса",
            "summary": "Диплома́т из Янта́рска",
            "aliases": ["Али́са", "Сова"],
            "tags": [],
            "properties": {
                "Происхождение": "Диплома́т из Янта́рска",
                "Псевдоним": "Сова",
                "Позывной": "Али́са",
                "Ранг": "Старший офицер"
            },
            "timing": {"label": "", "year": null},
            "sourceId": null,
            "sourceParagraph": null,
            "archived": false
        }))
        .unwrap();
        r.subcategory_id = Some("catalog-character".into());
        let rows = character_dossier(&w, &r, Cut::default(), true);
        assert_eq!(rows[0].label, text("Алиса"));
        assert!(rows.iter().all(|m| m.label != text("Подкатегория")));
        assert!(rows.iter().all(|m| m.label != text("Происхождение")));
        assert!(rows
            .iter()
            .any(|m| m.label == text("Другие имена") && m.value == "Сова"));
        assert!(rows.iter().all(|m| m.value != "Али́са · Али́са"));
        assert!(rows.iter().any(|m| m.label == text("Ранг")));
    }
}
const CATEGORIES: [&str; 9] = [
    "Все статьи",
    "Персонажи",
    "Предметы",
    "Способности",
    "Организации",
    "Страны",
    "География",
    "События",
    "Мироустройство",
];

fn category(w: &World, r: &Record) -> usize {
    let subcategory = r.subcategory_id.as_ref().and_then(|id| {
        w.subcategories
            .iter()
            .find(|subcategory| subcategory.id == *id)
    });
    match r.kind {
        Kind::Character => 1,
        Kind::Organization => 4,
        Kind::Country => 5,
        Kind::Place => 6,
        Kind::Event => 7,
        Kind::Lore => {
            let kind = view::type_label(w, r.kind, r.custom_type_id.as_deref());
            let section = [kind.as_str()]
                .into_iter()
                .chain(subcategory.map(|s| s.name.as_str()))
                .chain(r.tags.iter().map(String::as_str))
                .find_map(|label| {
                    let label = catalog_key(label);
                    label.split(|c: char| !c.is_alphabetic()).find_map(|word| {
                        if word.starts_with("артефакт")
                            || word.starts_with("предмет")
                            || word.starts_with("оружи")
                            || matches!(
                                word,
                                "item" | "items" | "artifact" | "artifacts" | "weapon" | "weapons"
                            )
                        {
                            Some(2)
                        } else if word.starts_with("способност")
                            || word.starts_with("техник")
                            || word.starts_with("заклинани")
                            || matches!(
                                word,
                                "ability" | "abilities" | "skill" | "skills" | "spell" | "spells"
                            )
                        {
                            Some(3)
                        } else {
                            None
                        }
                    })
                });
            section.unwrap_or(8)
        }
    }
}

fn wiki_kind(w: &World, r: &Record) -> String {
    if r.custom_type_id.is_none() {
        match category(w, r) {
            2 => return text("Предмет"),
            3 => return text("Способность"),
            _ => {}
        }
    }
    view::type_label(w, r.kind, r.custom_type_id.as_deref())
}

fn section_order(category: usize, heading: &str) -> usize {
    let heading = catalog_key(heading);
    if [
        "описание",
        "общие сведения",
        "overview",
        "general information",
        "description",
    ]
    .contains(&heading.as_str())
    {
        return 0;
    }
    let order: &[&str] = match category {
        1 => &[
            "внешност",
            "характер",
            "биограф",
            "истори",
            "способност",
            "цел",
            "appearance",
            "personality",
            "history",
            "abilit",
        ],
        2 => &[
            "внешност",
            "устройств",
            "происхожден",
            "назначен",
            "свойств",
            "использован",
            "владел",
            "appearance",
            "origin",
            "use",
        ],
        3 => &[
            "действи",
            "механик",
            "услови",
            "ограничен",
            "разновид",
            "обучен",
            "action",
            "mechanic",
            "limit",
        ],
        4 => &[
            "устройств",
            "состав",
            "традици",
            "правил",
            "истори",
            "structure",
            "members",
            "history",
        ],
        5 | 6 => &[
            "географ",
            "местност",
            "устройств",
            "управлен",
            "культур",
            "истори",
            "geograph",
            "government",
            "culture",
            "history",
        ],
        7 => &[
            "врем",
            "мест",
            "участ",
            "причин",
            "ход ",
            "последств",
            "time",
            "location",
            "participant",
            "cause",
        ],
        _ => &[],
    };
    order
        .iter()
        .position(|prefix| heading.starts_with(prefix))
        .map_or(usize::MAX, |index| index + 1)
}

fn preview(r: &Record) -> String {
    let summary = r.summary.split_whitespace().collect::<Vec<_>>().join(" ");
    match summary.char_indices().nth(155) {
        Some((end, _)) => format!("{}…", summary[..end].trim_end()),
        None => summary,
    }
}

fn short_value(value: &str, limit: usize) -> bool {
    let value = value.trim();
    !value.is_empty() && value.chars().count() <= limit
}

fn character_dossier(
    w: &World,
    r: &Record,
    cut: Cut,
    unscoped_allowed: bool,
) -> Vec<WikiMeta> {
    let _ = cut;
    let mut rows = vec![];
    let mut seen = HashSet::new();
    let normalized_summary = normalize_for_duplicate(&r.summary);
    let normalized_title = normalize_for_duplicate(&r.title);
    let collect = |keys: &[&str], limit: usize, suppress_summary: bool| {
        let mut out = Vec::new();
        if unscoped_allowed {
            for (key, value) in &r.properties {
                if keys.contains(&key.as_str()) && short_value(value, limit) {
                    let value = value.trim();
                    if suppress_summary && normalize_for_duplicate(value) == normalized_summary {
                        continue;
                    }
                    if !out.iter().any(|v: &String| v == value) {
                        out.push(value.to_string());
                    }
                }
            }
        }
        for fact in &r.facts {
            if fact.claim.status != writer_archive_core::analysis::ClaimStatus::Stated {
                continue;
            }
            if keys.contains(&fact.claim.field.as_str()) && short_value(&fact.claim.value, limit) {
                let value = fact.claim.value.trim();
                if suppress_summary && normalize_for_duplicate(value) == normalized_summary {
                    continue;
                }
                if !out.iter().any(|v: &String| v == value) {
                    out.push(value.to_string());
                }
            }
        }
        out
    };
    let add_values = |rows: &mut Vec<WikiMeta>,
                      seen: &mut HashSet<(String, String)>,
                      label: &str,
                      values: &[String]| {
        if values.is_empty() {
            return;
        }
        let value = values.join(" · ");
        if seen.insert((label.to_string(), value.clone())) {
            rows.push(WikiMeta { label: text(label).into(), value: value.into() });
        }
    };
    if unscoped_allowed {
        if let Some(subcategory) = r
            .subcategory_id
            .as_ref()
            .and_then(|id| w.subcategories.iter().find(|subcategory| subcategory.id == *id))
        {
            if short_value(&subcategory.name, 48) {
                let value = subcategory.name.trim();
                let normalized_subcategory = normalize_for_duplicate(value);
                let normalized_kind = normalize_for_duplicate(subcategory.kind.label());
                if !value.is_empty()
                    && normalized_subcategory != normalized_title
                    && normalized_subcategory != normalized_kind
                    && seen.insert(("Подкатегория".to_string(), value.to_string()))
                {
                    rows.push(WikiMeta { label: text("Подкатегория").into(), value: value.into() });
                }
            }
        }
    }
    let origin = collect(&["Происхождение", "Родина", "Откуда", "Происходит из"], 48, true);
    add_values(&mut rows, &mut seen, "Происхождение", &origin);
    let rank = collect(&["Ранг", "Звание", "Должность", "Сан"], 48, false);
    add_values(&mut rows, &mut seen, "Ранг", &rank);
    let affiliations = collect(
        &["Принадлежность", "Организация", "Фракция", "Гильдия", "Отряд"],
        64,
        false,
    );
    add_values(&mut rows, &mut seen, "Принадлежность", &affiliations);
    let status = collect(&["Состояние", "Положение", "Статус"], 64, false);
    add_values(&mut rows, &mut seen, "Статус", &status);
    let species = collect(
        &["Вид", "Раса", "Народ", "Вид", "Раса", "Народ"],
        96,
        true,
    );
    add_values(&mut rows, &mut seen, "Вид", &species);
    let abilities = collect(
        &["Способности", "Навыки", "Особые способности", "Ability", "Abilities"],
        96,
        true,
    );
    let mut compact_abilities = Vec::new();
    for value in abilities {
        if short_value(&value, 120)
            && normalize_for_duplicate(&value) != normalized_title
            && !compact_abilities
                .iter()
                .any(|existing: &String| normalize_for_duplicate(existing) == normalize_for_duplicate(&value))
        {
            compact_abilities.push(value);
        }
        if compact_abilities.len() == 2 {
            break;
        }
    }
    add_values(&mut rows, &mut seen, "Способности", &compact_abilities);
    let appearance = collect(&["Внешность", "Приметы"], 96, true);
    let mut compact_appearance = Vec::new();
    for value in appearance {
        if short_value(&value, 120)
            && normalize_for_duplicate(&value) != normalized_title
            && !compact_appearance
                .iter()
                .any(|existing: &String| normalize_for_duplicate(existing) == normalize_for_duplicate(&value))
        {
            compact_appearance.push(value);
        }
        if compact_appearance.len() == 2 {
            break;
        }
    }
    add_values(&mut rows, &mut seen, "Внешность", &compact_appearance);
    if unscoped_allowed {
        let mut aliases: Vec<String> = collect(&["Псевдоним", "Прозвище", "Имя", "Позывной"], 48, false)
            .into_iter()
            .filter(|v| normalize_for_duplicate(v) != normalized_title)
            .collect();
        for alias in &r.aliases {
            let alias = alias.trim();
            if short_value(alias, 48)
                && normalize_for_duplicate(alias) != normalized_title
                && !aliases.iter().any(|v| normalize_for_duplicate(v) == normalize_for_duplicate(alias))
            {
                aliases.push(alias.to_string());
            }
        }
        add_values(&mut rows, &mut seen, "Другие имена", &aliases);
    }
    if !rows.is_empty() {
        rows.insert(0, WikiMeta { label: text(&r.title).into(), value: "".into() });
    }
    rows
}

/// Compact sidebar for a character article while an active reading edition
/// exists. Built strictly from raw DIRECT statements that participate in the
/// reading edition, plus attached record aliases. Never invents text.
fn reading_dossier(
    r: &Record,
    proposal: &ArticleProposal,
    reading: &article_reading::Reading,
) -> Vec<WikiMeta> {
    let mut rows = vec![];

    // Header: record title with empty value
    rows.push(WikiMeta { label: text(&r.title).into(), value: String::new().into() });

    // Other names: distinct nonempty aliases, excluding the title, max 6
    let title_key = normalize_for_duplicate(&r.title);
    let mut aliases: Vec<String> = Vec::new();
    for alias in &r.aliases {
        let alias = alias.trim();
        if alias.is_empty() || normalize_for_duplicate(alias) == title_key {
            continue;
        }
        if !aliases.iter().any(|v| normalize_for_duplicate(v) == normalize_for_duplicate(alias)) {
            aliases.push(alias.to_string());
        }
    }
    aliases.truncate(6);
    if !aliases.is_empty() {
        rows.push(WikiMeta {
            label: text("Другие имена").into(),
            value: aliases.join(" · ").into(),
        });
    }

    if !reading.overview.is_empty() {
        let priority = [0usize, 2, 3, 4, 5, 6, 1, 7, 8, 9];
        let mut seen: Vec<String> = Vec::new();
        let mut pushed = 0usize;
        for &topic in &priority {
            if pushed >= 6 {
                break;
            }
            for h in &reading.overview {
                if pushed >= 6 {
                    break;
                }
                if h.topic != topic || h.inference || !h.title.is_empty() {
                    continue;
                }
                if h.fact.trim().is_empty() {
                    continue;
                }
                let key = normalize_for_duplicate(&h.fact);
                if seen.iter().any(|v| v == &key) {
                    continue;
                }
                seen.push(key);
                rows.push(WikiMeta {
                    label: text(article_reading::TOPICS[h.topic]).into(),
                    value: h.fact.as_str().into(),
                });
                pushed += 1;
            }
        }
        if pushed > 0 {
            return rows;
        }
    }

    // Flatten raw units: 1-based index -> ArticleStatement
    let raw_units: Vec<_> = proposal.sections.iter().flat_map(|s| &s.statements).collect();

    let review: HashSet<usize> = reading.review.iter().copied().collect();

    // Known names for standalone detection
    let mut known_names: Vec<String> = Vec::new();
    known_names.push(normalize_for_duplicate(&r.title));
    for alias in &r.aliases {
        let a = normalize_for_duplicate(alias);
        if !a.is_empty() {
            known_names.push(a);
        }
    }
    known_names.retain(|n| n.chars().count() >= 3);

    let is_standalone = |text_value: &str| -> bool {
        let trimmed = text_value.trim();
        if trimmed.chars().count() > 120 {
            return false;
        }
        let lower = trimmed.to_lowercase();
        // Vague anonymous pronoun start
        const VAGUE_STARTS: [&str; 12] = [
            "он ", "она ", "оно ", "они ", "его ", "её ", "ее ", "их ",
            "это ", "этот ", "эта ", "эти ",
        ];
        if VAGUE_STARTS.iter().any(|p| lower.starts_with(p)) {
            return false;
        }
        // Must mention a known name
        let norm = normalize_for_duplicate(trimmed);
        known_names.iter().any(|name| name.len() >= 3 && norm.contains(name.as_str()))
    };

    // Track already used statement indices for de-dup across groups
    let mut used_indices: HashSet<usize> = HashSet::new();

    let push_group = |label: &str, topic: usize, rows: &mut Vec<WikiMeta>, used: &mut HashSet<usize>| {
        let mut chosen: Option<(usize, String)> = None;
        for paragraph in &reading.paragraphs {
            if paragraph.topic != topic {
                continue;
            }
            for &unit_index in &paragraph.units {
                if review.contains(&unit_index) || used.contains(&unit_index) {
                    continue;
                }
                let Some(statement) = raw_units.get(unit_index.saturating_sub(1)).copied() else {
                    continue;
                };
                if statement.kind != StatementKind::Direct {
                    continue;
                }
                let stmt_text = statement.text.trim();
                if stmt_text.is_empty() || !is_standalone(stmt_text) {
                    continue;
                }
                chosen = Some((unit_index, stmt_text.to_string()));
                break;
            }
            if chosen.is_some() {
                break;
            }
        }
        if let Some((unit_index, stmt_text)) = chosen {
            used.insert(unit_index);
            rows.push(WikiMeta {
                label: text(label).into(),
                value: stmt_text.into(),
            });
        }
    };

    // ORDERED groups: Главное (0), Внешность (2), Характер и цели (3), Способности (4), Ограничения (5)
    push_group("Главное", 0, &mut rows, &mut used_indices);
    push_group("Внешность", 2, &mut rows, &mut used_indices);
    push_group("Характер и цели", 3, &mut rows, &mut used_indices);
    push_group("Способности", 4, &mut rows, &mut used_indices);
    push_group("Ограничения", 5, &mut rows, &mut used_indices);

    rows
}

fn normalize_for_duplicate(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .flat_map(|c| c.to_lowercase())
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn wiki_meta(w: &World, r: &Record, cut: Cut, unscoped_allowed: bool) -> Vec<WikiMeta> {
    if matches!(r.kind, Kind::Character) {
        return character_dossier(w, r, cut, unscoped_allowed);
    }
    let mut rows = vec![];
    let mut add = |label: &str, value: &str| {
        if !value.trim().is_empty() {
            rows.push(WikiMeta {
                label: text(label).into(),
                value: value.into(),
            });
        }
    };
    add("Тип записи", &wiki_kind(w, r));
    if let Some(subcategory) = r.subcategory_id.as_ref().and_then(|id| {
        w.subcategories
            .iter()
            .find(|subcategory| subcategory.id == *id)
    }) {
        add("Подкатегория", &subcategory.name);
    }
    add("Другие имена", &r.aliases.join(", "));
    if !r.timing.label.is_empty() {
        add("Время", &r.timing.label);
    } else if let Some(year) = r.timing.year {
        add("Год мира", &year.to_string());
    }
    if unscoped_allowed {
        for (key, value) in &r.properties {
            if key != "Дополнительные абзацы источника" {
                add(key, value);
            }
        }
    }
    for fact in &r.facts {
        if fact.claim.status == writer_archive_core::analysis::ClaimStatus::Stated {
            add(&fact.claim.field, &fact.claim.value);
        }
    }
    add("Теги", &r.tags.join(" · "));
    rows
}

fn wiki_line(w: &World, line: Line) -> WorldLine {
    let source = w
        .sources
        .iter()
        .find(|s| s.id == line.src)
        .map(|s| format!("{} · ¶ {}", s.title, line.p))
        .unwrap_or_default();
    WorldLine {
        title: text(&line.title).into(),
        text: line.text.into(),
        source: source.into(),
        id: line.src.into(),
        paragraph: line.p as i32,
        link: line.link.into(),
        issue: line.issue.into(),
        quote: "".into(),
        proofs: Default::default(),
    }
}

fn wiki_sections(
    tab: i32,
    rows: &[WorldLine],
    record: &Record,
    category: usize,
) -> Vec<WikiSection> {
    let mut sections: Vec<(String, Vec<WorldLine>)> = vec![];
    let mut seen = HashSet::new();
    for row in rows {
        let mut row = row.clone();
        let heading = match tab {
            0 => {
                if row.link != "" || row.title == text("Завершение связи") {
                    continue;
                }
                if row.source == ""
                    && (row.title == text("Другие имена")
                        || row.title == text("Теги")
                        || record
                            .properties
                            .keys()
                            .any(|key| row.title == key.as_str()))
                {
                    continue;
                }
                let (heading, status) = row.title.split_once(" · ").unwrap_or((&row.title, ""));
                let heading = if heading == text(record.kind.label()) {
                    text("Общие сведения")
                } else {
                    heading.to_owned()
                };
                row.title = status.into();
                row.title = text(row.title.as_str()).into();
                if let Some((statement, quote)) = row.text.split_once("\n«") {
                    row.quote = format!("«{quote}").into();
                    row.text = statement.into();
                }
                if row.text == record.summary.as_str() {
                    if row.source == "" {
                        continue;
                    }
                    row.text = "".into();
                }
                heading
            }
            7 => {
                if row.source == "" || !seen.insert((row.id.clone(), row.paragraph)) {
                    continue;
                }
                let heading = row
                    .source
                    .rsplit_once(" · ¶ ")
                    .map_or(row.source.as_str(), |(name, _)| name)
                    .to_owned();
                row.source = format!("¶ {}", row.paragraph).into();
                row.title = "".into();
                row.text = "".into();
                row.link = "".into();
                heading
            }
            _ => String::new(),
        };
        if let Some((_, group)) = sections.iter_mut().find(|(name, _)| name == &heading) {
            if tab == 0
                && !row.text.is_empty()
                && group.last().is_some_and(|last| {
                    last.title == row.title && last.text == row.text && last.link == row.link
                })
            {
                row.title = "".into();
                row.text = "".into();
            }
            group.push(row);
        } else {
            sections.push((heading, vec![row]));
        }
    }
    if tab == 0 {
        sections.sort_by_key(|(heading, _)| section_order(category, heading));
    }
    sections
        .into_iter()
        .map(|(heading, entries)| WikiSection {
            heading: heading.into(),
            entries: view::rows(entries),
        })
        .collect()
}

#[derive(Default)]
pub(crate) struct Library {
    pub index: Atlas,
    pub cut: Cut,
    pub projected: Option<(World, GraphIndex)>,
    pub current: String,
    pub draft: Option<(WikiDraftSeed, ArticleProposal, Vec<WikiCitation>)>,
}

impl App {
    /// Builds an evidence seed for the article synthesis workflow.
    ///
    /// Sources are accepted only when they are still stored in the current
    /// library (`self.library.current`, ignored if archived) and carry at least
    /// one `Stated` claim with a literal excerpt.
    ///
    /// Episode grouping: `episode_key` combines `source_id` with the start
    /// paragraph of the cited chapter (`chapter_start` of the indexed
    /// positions). A chapter is a conservative grouping: explicitly marked
    /// chapters of the same book count as separate sources, while a source
    /// without chapters (for example a comic) stays one whole source.
    pub(crate) fn wiki_draft_seed(&self, ui: &ArchiveWindow) -> Result<WikiDraftSeed> {
        let (world, _index) = self.graph_data()?;
        let record = world
            .records
            .iter()
            .find(|r| r.id == self.library.current && !r.archived)
            .ok_or("Запись не найдена")?;
        let mut names = Vec::new();
        let mut seen_names = HashSet::new();
        for candidate in std::iter::once(record.title.as_str()).chain(record.aliases.iter().map(|a| a.as_str())) {
            let normalized = candidate.trim().to_lowercase();
            if !normalized.is_empty() && seen_names.insert(normalized) {
                names.push(candidate.to_owned());
            }
        }
        let scan_sources = if !self.library.cut.active()
            && ui.get_world_origin() == 0
            && ui.get_world_status_filter() == 0
        {
            world.sources.iter().rev().map(|s| s.id.clone()).collect()
        } else {
            Vec::new()
        };
        let mut evidence = Vec::new();
        let mut citations = Vec::new();
        let mut seen = HashSet::new();
        let mut fact_number = 0usize;
        for fact in &record.facts {
            let claim = &fact.claim;
            if claim.status != writer_archive_core::analysis::ClaimStatus::Stated {
                continue;
            }
            let Some(source) = world.sources.iter().find(|source| source.id == fact.source_id) else {
                continue;
            };
            let source_id = fact.source_id.clone();
            let mut usable = None;
            for excerpt in &claim.evidence {
                let quote = excerpt.quote.trim();
                if quote.is_empty() {
                    continue;
                }
                let paragraph = excerpt.paragraph;
                if paragraph == 0 || paragraph > source.paragraph_count {
                    continue;
                }
                let key = (source_id.clone(), paragraph, quote.to_owned());
                if seen.insert((claim.field.clone(), claim.value.clone(), key.clone())) {
                    usable = Some((source_id.clone(), paragraph, quote.to_owned()));
                    break;
                }
            }
            let Some((source_id, paragraph, quote)) = usable else {
                continue;
            };
            fact_number += 1;
            let id = format!("f{fact_number}");
            let start = self
                .library
                .index
                .chapter_start(&source_id, paragraph)
                .unwrap_or(1);
            evidence.push(crate::world_model::ArticleEvidence {
                id: id.clone(),
                episode_key: format!("{source_id}#{start}"),
                field: claim.field.clone(),
                value: claim.value.clone(),
                excerpt: quote.clone(),
            });
            citations.push((id, source_id, paragraph));
        }
        if evidence.is_empty() && scan_sources.is_empty() {
            return Err("Нет подтверждённых фрагментов".into());
        }
        Ok(WikiDraftSeed {
            project_id: world.project.id.clone(),
            record_id: record.id.clone(),
            title: record.title.clone(),
            names,
            scan_sources,
            evidence,
            citations,
        })
    }

    /// Shows a synthesized article draft in the in-memory draft tab.
    ///
    /// The draft is accepted only when the article synthesis workflow is the
    /// active page, the wiki directory is not shown, the seed still matches a
    /// freshly rebuilt seed for the current library record, and the user is
    /// currently viewing that record.
    pub(crate) fn world_accept_draft(
        &mut self,
        ui: &ArchiveWindow,
        seed: &WikiDraftSeed,
        proposal: ArticleProposal,
        discovered_citations: Vec<WikiCitation>,
    ) -> Result<()> {
        let fresh = self.wiki_draft_seed(ui)?;
        if ui.get_page() != 8 || ui.get_wiki_directory() || fresh != *seed {
            return Err("Черновик устарел".into());
        }
        if seed.scan_sources.is_empty() {
            let mut citations = seed.citations.clone();
            citations.extend(discovered_citations);
            self.library.draft = Some((seed.clone(), proposal, citations));
        } else {
            let (proposal, citations) = persist_wiki_article(
                &self.archive,
                seed,
                proposal,
                discovered_citations,
            )?;
            self.library.draft = Some((seed.clone(), proposal, citations));
        }
        ui.set_world_tab(8);
        self.world_refresh(ui, None)
    }

    fn wiki_draft_sections(
        w: &World,
        proposal: &ArticleProposal,
        citations: &[WikiCitation],
    ) -> Vec<WikiSection> {
        proposal
            .sections
            .iter()
            .map(|section| {
                let mut entries = Vec::new();
                for statement in &section.statements {
                    let proofs = Self::wiki_proofs(w, citations, &statement.cited_fact_ids);
                    let mut row = wiki_line(w, Line::default());
                    row.text = statement.text.as_str().into();
                    if statement.kind == StatementKind::Inference {
                        row.title = text("Вывод по источникам").into();
                    }
                    row.source = "".into();
                    if let Some(first) = proofs.first() {
                        row.id = first.id.clone();
                        row.paragraph = first.paragraph;
                    }
                    row.proofs = view::rows(proofs);
                    entries.push(row);
                }
                WikiSection {
                    heading: section.heading.as_str().into(),
                    entries: view::rows(entries),
                }
            })
            .collect()
    }

    fn wiki_proofs(
        w: &World,
        citations: &[WikiCitation],
        ids: &[String],
    ) -> Vec<crate::WikiProof> {
        let mut seen = HashSet::new();
        let mut proofs = Vec::new();
        for (id, src, p) in citations {
            if !ids.iter().any(|cited| cited == id) || !seen.insert((src.as_str(), *p)) {
                continue;
            }
            let label = wiki_line(w, Line { src: src.clone(), p: *p, ..Default::default() }).source;
            proofs.push(crate::WikiProof {
                label,
                id: src.as_str().into(),
                paragraph: *p as i32,
            });
        }
        proofs
    }

    fn wiki_review_section(
        w: &World,
        proposal: &ArticleProposal,
        citations: &[WikiCitation],
        reading: &article_reading::Reading,
    ) -> Option<WikiSection> {
        let raw: Vec<_> = proposal.sections.iter().flat_map(|s| &s.statements).collect();
        let mut entries = Vec::new();
        for index in &reading.review {
            if let Some(statement) = raw.get(index.saturating_sub(1)) {
                let proofs = Self::wiki_proofs(w, citations, &statement.cited_fact_ids);
                let mut row = wiki_line(w, Line::default());
                row.text = statement.text.as_str().into();
                if statement.kind == StatementKind::Inference {
                    row.title = text("Проверить атрибуцию").into();
                }
                row.source = "".into();
                if let Some(first) = proofs.first() {
                    row.id = first.id.clone();
                    row.paragraph = first.paragraph;
                }
                row.proofs = view::rows(proofs);
                entries.push(row);
            }
        }
        if entries.is_empty() {
            None
        } else {
            Some(WikiSection {
                heading: "Проверить атрибуцию".into(),
                entries: view::rows(entries),
            })
        }
    }

    fn wiki_reading_sections(
        w: &World,
        proposal: &ArticleProposal,
        citations: &[WikiCitation],
        reading: &article_reading::Reading,
        include_topics: bool,
    ) -> Vec<WikiSection> {
        let raw: Vec<_> = proposal.sections.iter().flat_map(|s| &s.statements).collect();
        let mut sections = Vec::new();
        if include_topics && !reading.prose.is_empty() {
            let mut by_topic: Vec<Vec<&article_reading::overview::Highlight>> =
                vec![Vec::new(); article_reading::TOPICS.len()];
            for highlight in &reading.prose {
                if highlight.topic < by_topic.len() {
                    by_topic[highlight.topic].push(highlight);
                }
            }
            for (topic, topic_prose) in by_topic.iter_mut().enumerate() {
                if topic_prose.is_empty() {
                    if let Some(backup) = reading.overview.iter().find(|h| {
                        h.topic == topic && h.title.is_empty() && !h.units.is_empty()
                    }) {
                        topic_prose.push(backup);
                    }
                }
            }
            for (topic, topic_prose) in by_topic.iter().enumerate() {
                if topic_prose.is_empty() {
                    continue;
                }
                let heading: String = if topic == 0 {
                    text("Обзор").to_string()
                } else {
                    text(article_reading::TOPICS[topic]).to_string()
                };
                let mut rows = Vec::new();
                for highlight in topic_prose {
                    let mut ids = Vec::new();
                    let mut inference = highlight.inference;
                    for unit in &highlight.units {
                        if let Some(statement) = raw.get(unit.saturating_sub(1)) {
                            ids.extend(statement.cited_fact_ids.iter().cloned());
                            if statement.kind == StatementKind::Inference {
                                inference = true;
                            }
                        }
                    }
                    let proofs = Self::wiki_proofs(w, citations, &ids);
                    if proofs.is_empty() {
                        continue;
                    }
                    let mut row = wiki_line(w, Line::default());
                    row.text = highlight.text.as_str().into();
                    row.title = match (inference, highlight.title.is_empty()) {
                        (true, true) => text("Вывод по источникам"),
                        (true, false) => format!("{} · {}", highlight.title, text("Вывод по источникам")),
                        (false, true) => String::new(),
                        (false, false) => highlight.title.clone(),
                    }
                    .into();
                    if let Some(first) = proofs.first() {
                        row.id = first.id.clone();
                        row.paragraph = first.paragraph;
                    }
                    row.proofs = view::rows(proofs);
                    rows.push(row);
                }
                if rows.is_empty() {
                    continue;
                }
                for (page, chunk) in rows.chunks(6).enumerate() {
                    let caption = if page == 0 {
                        heading.clone()
                    } else {
                        format!("{} · {}", heading, page + 1)
                    };
                    sections.push(WikiSection {
                        heading: caption.into(),
                        entries: view::rows(chunk.to_vec()),
                    });
                }
            }
            if !sections.is_empty() {
                return sections;
            }
        }

        let mut intro = Vec::new();
        for h in &reading.overview {
            if include_topics != h.title.is_empty() {
                continue;
            }
            let mut ids = Vec::new();
            let mut inference = h.inference;
            for unit in &h.units {
                if let Some(statement) = raw.get(unit.saturating_sub(1)) {
                    ids.extend(statement.cited_fact_ids.iter().cloned());
                    if statement.kind == StatementKind::Inference {
                        inference = true;
                    }
                }
            }
            let proofs = Self::wiki_proofs(w, citations, &ids);
            if proofs.is_empty() {
                continue;
            }
            let mut row = wiki_line(w, Line::default());
            row.text = h.text.as_str().into();
            let label: String = if !h.title.is_empty() {
                h.title.clone()
            } else if h.topic == 0 {
                String::new()
            } else {
                text(article_reading::TOPICS[h.topic])
            };
            row.title = match (inference, label.is_empty()) {
                (true, true) => text("Вывод по источникам"),
                (true, false) => format!("{} · {}", label, text("Вывод по источникам")),
                _ => label,
            }
            .into();
            if let Some(first) = proofs.first() {
                row.id = first.id.clone();
                row.paragraph = first.paragraph;
            }
            row.proofs = view::rows(proofs);
            intro.push(row);
        }
        if !intro.is_empty() {
            let (page_size, heading) = if include_topics {
                (10, text("Обзор"))
            } else {
                (6, text("Обзор"))
            };
            let pages: Vec<_> = intro.chunks(page_size).collect();
            if pages.len() > 1 {
                for (page, chunk) in pages.iter().enumerate() {
                    sections.push(WikiSection {
                        heading: format!("{} · {}", page + 1, &chunk[0].title).into(),
                        entries: view::rows(chunk.to_vec()),
                    });
                }
            } else {
                sections.push(WikiSection {
                    heading: heading.into(),
                    entries: view::rows(pages.into_iter().next().unwrap().to_vec()),
                });
            }
        }
        let mut by_topic: Vec<Vec<&article_reading::Paragraph>> = vec![Vec::new(); article_reading::TOPICS.len()];
        for paragraph in &reading.paragraphs {
            if include_topics || paragraph.topic == 4 || paragraph.topic == 5 {
                if let Some(bucket) = by_topic.get_mut(paragraph.topic) {
                    bucket.push(paragraph);
                }
            }
        }
        for (topic, paragraphs) in by_topic.into_iter().enumerate() {
            if paragraphs.is_empty() {
                continue;
            }
            for (page, chunk) in paragraphs.chunks(8).enumerate() {
                let mut entries = Vec::new();
                for paragraph in chunk {
                    let mut ids = Vec::new();
                    let mut inference = false;
                    for unit in &paragraph.units {
                        if let Some(statement) = raw.get(unit.saturating_sub(1)) {
                            ids.extend(statement.cited_fact_ids.iter().cloned());
                            if statement.kind == StatementKind::Inference {
                                inference = true;
                            }
                        }
                    }
                    let proofs = Self::wiki_proofs(w, citations, &ids);
                    let mut row = wiki_line(w, Line::default());
                    row.text = paragraph.text.as_str().into();
                    if inference {
                        row.title = text("Вывод по источникам").into();
                    }
                    row.source = "".into();
                    if let Some(first) = proofs.first() {
                        row.id = first.id.clone();
                        row.paragraph = first.paragraph;
                    }
                    row.proofs = view::rows(proofs);
                    entries.push(row);
                }
                let heading = if page == 0 {
                    article_reading::TOPICS[topic].to_owned()
                } else {
                    format!("{} · {}", article_reading::TOPICS[topic], page + 1)
                };
                sections.push(WikiSection {
                    heading: heading.into(),
                    entries: view::rows(entries),
                });
            }
        }
        sections
    }
}
fn evidence_filter(ui: &ArchiveWindow, w: &mut World) {
    use writer_archive_core::analysis::ClaimStatus::*;
    let origin = w
        .sources
        .iter()
        .rev()
        .nth((ui.get_world_origin() - 1) as usize)
        .map(|s| s.id.clone());
    let status = [Stated, Attributed, Uncertain, Planned, InGame]
        .get((ui.get_world_status_filter() - 1) as usize)
        .copied();
    library::restrict(w, origin.as_deref(), status)
}
impl App {
    pub(crate) fn graph_data(&self) -> Result<(&World, &GraphIndex)> {
        if let Some((w, i)) = &self.library.projected {
            return Ok((w, i));
        }
        Ok((
            self.world.as_ref().ok_or("Откройте проект.")?,
            &self.graph_index,
        ))
    }
    pub(crate) fn load_library(&mut self, ui: &ArchiveWindow, reset: bool) -> Result<()> {
        if reset {
            self.library = Library::default();
            ui.set_world_origin(0);
            ui.set_world_status_filter(0);
            self.library.cut.include_unknown = true;
            ui.set_world_year("".into());
            ui.set_world_chapter(0);
            ui.set_world_unknown(true);
            ui.set_world_tab(0);
            ui.set_world_query("".into());
            ui.set_wiki_directory(true);
            ui.set_wiki_category(0);
            ui.set_wiki_page(0);
            ui.set_world_target(-1);
            ui.set_world_excerpt("".into());
            ui.set_world_picture(Default::default());
        }
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        self.library.index = self.archive.refresh_atlas(world, &self.library.index)?;
        self.graph_index.periods = self.library.index.periods.clone();
        ui.set_world_origins(view::strings(
            std::iter::once(crate::i18n::text("Все источники"))
                .chain(world.sources.iter().rev().map(|s| s.title.clone())),
        ));
        ui.set_world_chapters(view::strings(
            std::iter::once(crate::i18n::text("Известно читателю · вся серия"))
                .chain(self.library.index.chapters.iter().map(|t| format!("≤ {t}"))),
        ));
        self.apply_world_cut(ui)
    }
    pub(crate) fn apply_world_cut(&mut self, ui: &ArchiveWindow) -> Result<()> {
        let text = ui.get_world_year();
        let year = if text.trim().is_empty() {
            None
        } else {
            Some(
                text.trim()
                    .parse::<i32>()
                    .map_err(|_| "Год должен быть целым числом.")?,
            )
        };
        let cut = Cut {
            year,
            chapter: (ui.get_world_chapter() - 1).try_into().ok(),
            include_unknown: ui.get_world_unknown(),
        };
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        self.library.cut = cut;
        self.library.projected = if cut.active()
            || self.library.index.joined()
            || ui.get_world_origin() > 0
            || ui.get_world_status_filter() > 0
        {
            let mut w = self.library.index.project(world, cut);
            evidence_filter(ui, &mut w);
            let mut i = GraphIndex::new(&w);
            i.periods = w
                .relations
                .iter()
                .filter_map(|e| Some((e.id.clone(), self.library.index.visible_period(e, cut)?)))
                .collect();
            Some((w, i))
        } else {
            None
        };
        if self.graph_moment.as_ref().is_some_and(|id| {
            self.graph_data()
                .is_ok_and(|(w, _)| !w.records.iter().any(|r| &r.id == id))
        }) {
            self.graph_moment = None;
        }
        ui.set_graph_card(Default::default());
        ui.set_world_excerpt("".into());
        ui.set_world_picture(Default::default());
        if ui.get_page() == 8 {
            self.world_refresh(ui, None)?;
        }
        if ui.get_page() == 2 {
            self.update_graph(ui)?
        }
        Ok(())
    }
    pub(crate) fn open_world(&mut self, ui: &ArchiveWindow, id: &str) -> Result<()> {
        if !id.is_empty() {
            self.library.current = id.into();
        }
        ui.set_wiki_directory(id.is_empty());
        ui.set_world_tab(0);
        ui.set_world_library(true);
        ui.set_page(8);
        ui.set_form(0);
        self.world_refresh(ui, None)
    }
    pub(crate) fn wiki_catalog(&mut self, ui: &ArchiveWindow) -> Result<()> {
        if self.library.current.is_empty() || ui.get_wiki_directory() {
            return Ok(());
        }
        ui.set_page(0);
        ui.set_world_library(false);
        self.reveal_record(ui, self.library.current.clone())
    }
    pub(crate) fn world_refresh(&mut self, ui: &ArchiveWindow, pick: Option<usize>) -> Result<()> {
        let (w, _) = self.graph_data()?;
        let cut = self.library.cut;
        let unscoped_allowed = !cut.active()
            && self.library.cut.year.is_none()
            && ui.get_world_origin() == 0
            && ui.get_world_status_filter() == 0;
        let atlas = &self.library.index;
        let targets = library::search(w, "");
        let query = ui.get_world_query();
        let hits = library::search(w, &query);
        let mut counts = [0; CATEGORIES.len()];
        let filter = ui.get_wiki_category() as usize;
        let results: Vec<_> = hits
            .into_iter()
            .filter(|r| {
                let category = category(w, r);
                counts[0] += 1;
                counts[category] += 1;
                filter == 0 || filter == category
            })
            .collect();
        let labels = |r: &&writer_archive_core::model::Record| {
            format!(
                "{} · {}",
                r.title,
                view::type_label(w, r.kind, r.custom_type_id.as_deref())
            )
        };
        ui.set_world_names(view::strings(results.iter().map(labels)));
        ui.set_world_targets(view::strings(targets.iter().map(labels)));
        ui.set_wiki_project(w.project.name.as_str().into());
        ui.set_wiki_categories(view::rows(
            CATEGORIES
                .iter()
                .zip(counts)
                .map(|(label, count)| WikiCategory {
                    label: text(label).into(),
                    count,
                })
                .collect(),
        ));
        let pages = results.len().div_ceil(INDEX_PAGE_SIZE).max(1);
        let page = (ui.get_wiki_page().max(0) as usize).min(pages - 1);
        ui.set_wiki_page(page as i32);
        ui.set_wiki_pages(pages as i32);
        ui.set_wiki_count(results.len() as i32);
        ui.set_wiki_items(view::rows(
            results
                .iter()
                .skip(page * INDEX_PAGE_SIZE)
                .take(INDEX_PAGE_SIZE)
                .map(|r| WikiItem {
                    id: r.id.as_str().into(),
                    title: r.title.as_str().into(),
                    kind: wiki_kind(w, r).into(),
                    summary: preview(r).into(),
                    picture: self.pictured_item(r, w, false).picture,
                })
                .collect(),
        ));
        ui.set_world_excerpt("".into());
        ui.set_world_picture(Default::default());
        if pick.is_some() {
            ui.set_wiki_directory(false);
        }
        let selected = match pick {
            Some(i) => results.get(i).copied(),
            None if !ui.get_wiki_directory() => targets
                .iter()
                .copied()
                .find(|r| r.id == self.library.current),
            None => None,
        };
        let Some(r) = selected else {
            ui.set_wiki_directory(true);
            ui.set_world_current(-1);
            ui.set_world_title("".into());
            ui.set_world_lines(Default::default());
            ui.set_wiki_sections(Default::default());
            ui.set_world_notice("".into());
            ui.set_wiki_reading(false);
            ui.set_wiki_section_names(view::strings(std::iter::empty::<String>()));
            return Ok(());
        };
        let current = r.id.clone();
        let mut notice = String::new();
        let rows = match ui.get_world_tab() {
            1 => {
                let issues = atlas.issues(w, r);
                if issues.is_empty() {
                    notice = crate::i18n::text("Явных расхождений в статье не найдено.")
                }
                issues
            }
            2 => {
                if let (Ok(first), Some(last)) =
                    (ui.get_world_compare().trim().parse::<i32>(), cut.year)
                {
                    let mut before = atlas.project(
                        self.world.as_ref().unwrap(),
                        Cut {
                            year: Some(first),
                            ..cut
                        },
                    );
                    evidence_filter(ui, &mut before);
                    let list = library::changes(&before, w, &current);
                    notice = format!("{first} → {last} · ± {}", list.len());
                    list
                } else {
                    notice = crate::i18n::text("Задайте год мира и исходный год для сравнения.");
                    vec![]
                }
            }
            3 => {
                let depth = self.preferences.graph.depth.max(0) as usize;
                if let Some(t) = targets.get(ui.get_world_target() as usize) {
                    let mut graph = w.clone();
                    let (_, idx) = self.graph_data()?;
                    let events = idx.events(w);
                    let scope = self.graph_filters.scope(&events);
                    let allowed = w
                        .records
                        .iter()
                        .filter(|n| n.id == r.id || scope.matches_card(n))
                        .map(|n| n.id.as_str())
                        .collect::<std::collections::HashSet<_>>();
                    graph.relations.retain(|e| {
                        allowed.contains(e.source_id.as_str())
                            && allowed.contains(e.target_id.as_str())
                            && scope.matches_link(
                                e,
                                &writer_archive_core::storage::catalog_key(&e.label),
                            )
                    });
                    let path = atlas.path(&graph, &r.id, &t.id, depth, ui.get_world_directed());
                    notice = if path.is_empty() {
                        format!("{} · ≤ {depth}", crate::i18n::text("Путь не найден"))
                    } else {
                        format!(
                            "{} · {} / {depth}",
                            crate::i18n::text("Число переходов"),
                            path.len() - 1
                        )
                    };
                    path.iter()
                        .enumerate()
                        .filter_map(|(i, (id, link))| {
                            let dest = targets.iter().find(|r| &r.id == id)?;
                            let edge = link
                                .as_ref()
                                .and_then(|key| graph.relations.iter().find(|e| &e.id == key));
                            let proof = edge.and_then(|e| e.evidence.as_ref());
                            Some(Line {
                                title: format!("{} · {}", i, edge.map_or("", |e| &e.label)),
                                text: dest.title.clone(),
                                link: id.clone(),
                                src: proof.map_or_else(String::new, |p| p.source_id.clone()),
                                p: proof.map_or(0, |p| p.paragraph),
                                ..Default::default()
                            })
                        })
                        .collect()
                } else {
                    notice = crate::i18n::text(
                        "Выберите конечную статью. Действуют фильтры и глубина графа.",
                    );
                    vec![]
                }
            }
            4 => {
                let mut known =
                    atlas.project(self.world.as_ref().unwrap(), Cut { year: None, ..cut });
                evidence_filter(ui, &mut known);
                let lines = atlas.history(&known, &r.id, cut);
                if lines.is_empty() {
                    notice = crate::i18n::text("Нет сведений для хронологии.");
                }
                lines
            }
            6 => atlas
                .article(w, r, cut)
                .into_iter()
                .filter(|l| !l.link.is_empty() || l.title == "Завершение связи")
                .collect(),
            8 => Vec::new(),
            _ => atlas.article(w, r, cut),
        };
        let tab = ui.get_world_tab();
        let lines: Vec<_> = rows.into_iter().map(|line| wiki_line(w, line)).collect();
        let category = category(w, r);
        let active_reading = if unscoped_allowed && matches!(tab, 0 | 8 | 9) {
            wiki_articles::load_reading(&self.archive, w, &r.id).ok().flatten()
        } else {
            None
        };
        let sections = if tab == 8 {
            let seed = self.wiki_draft_seed(ui).ok();
            let in_memory = self.library.draft.as_ref().filter(|(in_memory, _, _)| {
                seed.as_ref().is_some_and(|fresh| fresh == in_memory)
            });
            let mut sections = Vec::new();
            if let Some((article, reading)) = active_reading.as_ref() {
                if let Some(section) =
                    Self::wiki_review_section(w, &article.proposal, &article.citations, reading)
                {
                    sections.push(section);
                }
            }
            if let Some((_, proposal, citations)) = in_memory {
                sections.extend(Self::wiki_draft_sections(w, proposal, citations));
            } else if unscoped_allowed {
                if let Some(stored) =
                    wiki_articles::load_wiki_article(&self.archive, w, &r.id).ok().flatten()
                {
                    sections.extend(Self::wiki_draft_sections(
                        w,
                        &stored.proposal,
                        &stored.citations,
                    ));
                }
            }
            sections
        } else if tab == 0 {
            if let Some((article, reading)) = active_reading.as_ref() {
                Self::wiki_reading_sections(w, &article.proposal, &article.citations, reading, true)
            } else {
                wiki_sections(tab, &lines, r, category)
            }
        } else if tab == 9 {
            if let Some((article, reading)) = active_reading.as_ref() {
                Self::wiki_reading_sections(w, &article.proposal, &article.citations, reading, false)
            } else {
                let filtered: Vec<_> = lines
                    .iter()
                    .filter(|row| {
                        let heading = row.title.as_str();
                        let heading = heading.split_once(" · ").map(|(h, _)| h).unwrap_or(heading);
                        heading == "Умения"
                            || heading == "Способности"
                            || heading == text("Умения")
                            || heading == text("Способности")
                    })
                    .cloned()
                    .collect();
                let sections = wiki_sections(0, &filtered, r, category);
                if sections.is_empty() {
                    notice = text("Сведений об умениях и способностях пока нет.");
                }
                sections
            }
        } else if tab == 10 {
            wiki_sections(0, &lines, r, category)
        } else {
            wiki_sections(tab, &lines, r, category)
        };
        ui.set_wiki_reading(active_reading.is_some());
        ui.set_wiki_section_names(view::strings(sections.iter().map(|section| section.heading.to_string())));
        if sections.is_empty() && notice.is_empty() {
            notice = match tab {
                6 => text("На выбранном срезе связей нет."),
                7 => text("К статье ещё не привязаны источники."),
                8 => text("Черновик статьи пока пуст."),
                _ if r.summary.is_empty() => text("В статье пока нет описания."),
                _ => String::new(),
            };
        }
        ui.set_world_current(
            results
                .iter()
                .position(|item| item.id == r.id)
                .map_or(-1, |i| i as i32),
        );
        ui.set_world_title(r.title.as_str().into());
        ui.set_wiki_kind(wiki_kind(w, r).into());
        ui.set_wiki_group(text(CATEGORIES[category]).into());
        ui.set_wiki_lead(if active_reading.is_some() { "".into() } else { r.summary.as_str().into() });
        ui.set_wiki_cover(self.pictured_item(r, w, false).picture);
        let meta_rows = match (tab, &active_reading) {
            (0, Some((article, reading))) if r.kind == Kind::Character => {
                reading_dossier(r, &article.proposal, reading)
            }
            _ => wiki_meta(w, r, cut, unscoped_allowed),
        };
        ui.set_wiki_meta(view::rows(meta_rows));
        ui.set_wiki_sections(view::rows(sections));
        ui.set_world_notice(notice.into());
        ui.set_world_lines(view::rows(lines));
        self.library.current = current;
        Ok(())
    }
    pub(crate) fn world_graph(&mut self, ui: &ArchiveWindow) -> Result<()> {
        self.graph_focus = self.library.current.clone();
        self.graph_moment = None;
        ui.set_world_library(false);
        ui.set_page(2);
        self.update_graph(ui)
    }
    pub(crate) fn world_proof(&self, ui: &ArchiveWindow, src: &str, p: i32) -> Result<()> {
        let (w, _) = self.graph_data()?;
        let doc = self.archive.source(&w.project.id, src)?;
        let line = doc
            .body
            .lines()
            .filter(|l| !l.trim().is_empty())
            .nth((p - 1) as usize)
            .ok_or("Абзац не найден.")?;
        let frame = self.archive.comic_region(&w.project.id, src, p as u32)?;
        if let Some((bytes, region)) = frame {
            ui.set_world_picture(crate::comics::frame_preview(&bytes, region.rect)?);
            ui.set_wiki_proof_page(crate::comics::preview(&bytes, region.rect)?);
        } else {
            ui.set_world_picture(Default::default());
            ui.set_wiki_proof_page(Default::default());
        }
        let excerpt = crate::comics::readable_text(line);
        ui.set_world_excerpt(format!("{} · ¶ {p}\n\n{excerpt}", doc.info.title).into());
        Ok(())
    }
    pub(crate) fn explain(&mut self, ui: &ArchiveWindow, key: &str, text: &str) -> Result<()> {
        let (w, _) = self.graph_data()?;
        self.archive
            .explain_issue(&w.project.id, &self.library.current, key, text)?;
        self.library.index = self.archive.refresh_atlas(w, &self.library.index)?;
        self.world_refresh(ui, None)
    }
}
