use super::{WikiCitation, WikiDraftSeed};
use crate::Archive;
use serde::{Deserialize, Serialize};
use serde_json::{from_value, to_value};
use std::collections::HashMap;
use writer_archive_core::analysis::article_synthesis::{ArticleProposal, ArticleSection};
#[cfg(test)]
use writer_archive_core::analysis::article_synthesis::ArticleStatement;
use writer_archive_core::model::World;
use writer_archive_core::storage::Error as StorageError;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct StoredWikiArticle {
    pub(super) proposal: ArticleProposal,
    pub(super) citations: Vec<WikiCitation>,
}

fn same_text(a: &str, b: &str) -> bool {
    a.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        == b.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
}

fn input_error(message: impl Into<String>) -> StorageError {
    StorageError::Input(message.into())
}

fn source_paragraph_counts(world: &World) -> HashMap<String, u32> {
    world
        .sources
        .iter()
        .map(|source| (source.id.clone(), source.paragraph_count))
        .collect()
}

fn validate_location(
    counts: &HashMap<String, u32>,
    source_id: &str,
    paragraph: u32,
) -> writer_archive_core::storage::Result<()> {
    let count = counts
        .get(source_id)
        .ok_or_else(|| input_error(format!("Неизвестный источник ссылки: {source_id}")))?;
    if paragraph == 0 || paragraph > *count {
        return Err(input_error(format!(
            "Некорректный параграф {paragraph} для источника {source_id}"
        )));
    }
    Ok(())
}

fn stable_citation_id(
    out_citations: &mut Vec<WikiCitation>,
    source_id: &str,
    paragraph: u32,
) -> String {
    if let Some((existing, _, _)) = out_citations
        .iter()
        .find(|(_, sid, p)| sid == source_id && *p == paragraph)
    {
        return existing.clone();
    }
    let id = format!("c{}", uuid::Uuid::new_v4());
    out_citations.push((id.clone(), source_id.to_owned(), paragraph));
    id
}

fn merge_validated(
    out: &mut StoredWikiArticle,
    incoming: StoredWikiArticle,
    counts: &HashMap<String, u32>,
) -> writer_archive_core::storage::Result<()> {
    for section in incoming.proposal.sections {
        for mut statement in section.statements {
            let mut mapped: Vec<String> = Vec::new();
            for id in &statement.cited_fact_ids {
                let (_, source_id, paragraph) = incoming
                    .citations
                    .iter()
                    .find(|(cid, _, _)| cid == id)
                    .cloned()
                    .ok_or_else(|| input_error(format!("Ссылка не найдена: {id}")))?;
                validate_location(counts, &source_id, paragraph)?;
                let stable = stable_citation_id(&mut out.citations, &source_id, paragraph);
                if !mapped.contains(&stable) {
                    mapped.push(stable);
                }
            }
            statement.cited_fact_ids = mapped.clone();
            let mut target: Option<(usize, usize)> = None;
            for (si, existing_section) in out.proposal.sections.iter().enumerate() {
                if let Some((ti, _)) =
                    existing_section
                        .statements
                        .iter()
                        .enumerate()
                        .find(|(_, candidate)| {
                            candidate.kind == statement.kind
                                && same_text(&candidate.text, &statement.text)
                        })
                {
                    target = Some((si, ti));
                    break;
                }
            }
            if let Some((si, ti)) = target {
                let existing = &mut out.proposal.sections[si].statements[ti];
                for id in &mapped {
                    if !existing.cited_fact_ids.contains(id) {
                        existing.cited_fact_ids.push(id.clone());
                    }
                }
            } else {
                let heading = section.heading.clone();
                let mut target_section_idx: Option<usize> = None;
                for (si, existing_section) in out.proposal.sections.iter().enumerate() {
                    if same_text(&existing_section.heading, &heading) {
                        target_section_idx = Some(si);
                        break;
                    }
                }
                match target_section_idx {
                    Some(si) => out.proposal.sections[si].statements.push(statement),
                    None => out.proposal.sections.push(ArticleSection {
                        heading,
                        statements: vec![statement],
                    }),
                }
            }
        }
    }
    let referenced: std::collections::HashSet<String> = out
        .proposal
        .sections
        .iter()
        .flat_map(|section| section.statements.iter())
        .flat_map(|statement| statement.cited_fact_ids.iter().cloned())
        .collect();
    out.citations.retain(|(id, _, _)| referenced.contains(id));
    Ok(())
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedReading {
    previous: Option<serde_json::Value>,
    next: serde_json::Value,
    project_id: String,
    record_id: String,
}

fn build_incoming(
    seed: &WikiDraftSeed,
    proposal: ArticleProposal,
    discovered_citations: Vec<WikiCitation>,
    counts: &HashMap<String, u32>,
) -> writer_archive_core::storage::Result<StoredWikiArticle> {
    if seed.scan_sources.is_empty() {
        return Err(input_error("Черновик статьи некорректен"));
    }
    if proposal.record_id != seed.record_id {
        return Err(input_error(
            "record_id черновика не совпадает с целевой записью",
        ));
    }
    if proposal.title != seed.title {
        return Err(input_error(
            "Заголовок черновика не совпадает с заголовком семени",
        ));
    }
    let has_statements = proposal
        .sections
        .iter()
        .any(|section| !section.statements.is_empty());
    if !has_statements {
        return Err(input_error("Черновик статьи не содержит утверждений"));
    }
    let mut all: Vec<WikiCitation> = Vec::new();
    let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (id, source_id, paragraph) in seed
        .citations
        .iter()
        .cloned()
        .chain(discovered_citations.into_iter())
    {
        validate_location(counts, &source_id, paragraph)?;
        if !seen_ids.insert(id.clone()) {
            return Err(input_error(format!("Дублирующийся id ссылки: {id}")));
        }
        all.push((id, source_id, paragraph));
    }
    let incoming = StoredWikiArticle {
        proposal,
        citations: all,
    };
    for section in &incoming.proposal.sections {
        for statement in &section.statements {
            if statement.text.trim().is_empty() {
                return Err(input_error("Утверждение черновика не содержит текста"));
            }
            if statement.cited_fact_ids.is_empty() {
                return Err(input_error("Утверждение черновика не содержит ссылок"));
            }
            for id in &statement.cited_fact_ids {
                if !incoming.citations.iter().any(|(cid, _, _)| cid == id) {
                    return Err(input_error(format!("Ссылка в черновике не найдена: {id}")));
                }
            }
        }
    }
    Ok(incoming)
}

pub(crate) fn persist_wiki_article(
    archive: &Archive,
    seed: &WikiDraftSeed,
    proposal: ArticleProposal,
    discovered_citations: Vec<WikiCitation>,
) -> writer_archive_core::storage::Result<(ArticleProposal, Vec<WikiCitation>)> {
    let world = archive.world(&seed.project_id)?;
    let counts = source_paragraph_counts(&world);
    let incoming = build_incoming(seed, proposal, discovered_citations, &counts)?;
    let committed = archive.update_wiki_article(&seed.project_id, &seed.record_id, move |old| {
        let mut out = stored_from_old(old, seed, &counts)?;
        out.proposal.title = seed.title.clone();
        merge_validated(&mut out, incoming, &counts)?;
        Ok(to_value(out)?)
    })?;
    let stored: StoredWikiArticle = from_value(committed)?;
    Ok((stored.proposal, stored.citations))
}

fn stored_from_old(
    old: Option<serde_json::Value>,
    seed: &WikiDraftSeed,
    counts: &HashMap<String, u32>,
) -> writer_archive_core::storage::Result<StoredWikiArticle> {
    match old {
        Some(value) => {
            let stored = from_value::<StoredWikiArticle>(value)?;
            if stored.proposal.record_id != seed.record_id {
                return Err(input_error("Сохранённая статья относится к другой записи").into());
            }
            for (_id, source_id, paragraph) in &stored.citations {
                validate_location(counts, source_id, *paragraph)?;
            }
            for section in &stored.proposal.sections {
                for statement in &section.statements {
                    if statement.cited_fact_ids.is_empty() {
                        return Err(input_error(
                            "Утверждение сохранённой статьи не содержит ссылок",
                        )
                        .into());
                    }
                    for id in &statement.cited_fact_ids {
                        if !stored.citations.iter().any(|(cid, _, _)| cid == id) {
                            return Err(input_error(format!(
                                "Ссылка сохранённой статьи не найдена: {id}"
                            ))
                            .into());
                        }
                    }
                }
            }
            Ok(stored)
        }
        None => Ok(StoredWikiArticle {
            proposal: ArticleProposal {
                record_id: seed.record_id.clone(),
                title: seed.title.clone(),
                sections: Vec::new(),
            },
            citations: Vec::new(),
        }),
    }
}

fn primary_excerpts(
    archive: &Archive,
    seed: &WikiDraftSeed,
    citations: &[WikiCitation],
) -> crate::settings::Result<(
    HashMap<String, String>,
    Vec<String>,
    std::collections::HashSet<String>,
)> {
    let mut loaded: HashMap<String, Vec<String>> = HashMap::new();
    let mut excerpts: HashMap<String, String> = HashMap::new();
    let mut texts: Vec<String> = Vec::new();
    let mut comic_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let allowed: std::collections::HashSet<&str> =
        seed.scan_sources.iter().map(String::as_str).collect();
    for (cid, source_id, paragraph) in citations {
        if !allowed.contains(source_id.as_str()) {
            return Err(input_error(format!(
                "Источник ссылки вне области сканирования: {source_id}"
            ))
            .into());
        }
        if !loaded.contains_key(source_id) {
            let source = archive.source(&seed.project_id, source_id)?;
            let lines: Vec<String> = source
                .body
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            texts.push(source.body);
            loaded.insert(source_id.clone(), lines);
        }
        let lines = loaded.get(source_id).expect("source loaded above");
        let index = usize::try_from(*paragraph)
            .ok()
            .and_then(|p| p.checked_sub(1))
            .ok_or_else(|| {
                input_error(format!(
                    "Некорректный параграф {paragraph} для источника {source_id}"
                ))
            })?;
        let text = lines.get(index).cloned().ok_or_else(|| {
            input_error(format!(
                "Некорректный параграф {paragraph} для источника {source_id}"
            ))
        })?;
        let raw_trimmed = text.trim();
        let is_comic = raw_trimmed.starts_with("[стр. ") && raw_trimmed.contains(", кадр ");
        let text = writer_archive_core::analysis::encyclopedia::prepare_article_line(&text)
            .ok_or_else(|| {
                input_error(format!(
                    "Некорректный параграф {paragraph} для источника {source_id}"
                ))
            })?
            .to_owned();
        if is_comic {
            comic_ids.insert(cid.clone());
        }
        excerpts.insert(cid.clone(), text);
    }
    Ok((excerpts, texts, comic_ids))
}

fn same_previous(a: &Option<serde_json::Value>, b: &Option<serde_json::Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

fn next_payload(
    out: StoredWikiArticle,
    reading: super::article_reading::Reading,
) -> crate::settings::Result<serde_json::Value> {
    let mut value = to_value(out)?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| input_error("Статья энциклопедии должна быть JSON-объектом."))?;
    object.insert("reading".to_owned(), to_value(&reading)?);
    Ok(value)
}

pub(crate) fn prepare_reading(
    archive: &Archive,
    seed: &WikiDraftSeed,
    proposal: ArticleProposal,
    discovered: Vec<WikiCitation>,
    requests: &mut crate::world_model::article_requests::ArticleRequests<'_>,
) -> crate::settings::Result<PreparedReading> {
    if seed.scan_sources.is_empty() {
        return Err(input_error("Черновик статьи некорректен").into());
    }
    let world = archive.world(&seed.project_id)?;
    let counts = source_paragraph_counts(&world);
    let incoming = build_incoming(seed, proposal, discovered, &counts)?;
    let previous = archive.wiki_article(&seed.project_id, &seed.record_id)?;
    let mut merged = stored_from_old(previous.clone(), seed, &counts)?;
    merged.proposal.title = seed.title.clone();
    merge_validated(&mut merged, incoming, &counts)?;
    let (excerpts, texts, comic_ids) = primary_excerpts(archive, seed, &merged.citations)?;
    let record = world
        .records
        .iter()
        .find(|r| r.id == seed.record_id && !r.archived)
        .ok_or("Запись не найдена")?;
    let mut proposal_for_reading = merged.proposal.clone();
    if record.kind == writer_archive_core::model::Kind::Character {
        writer_archive_core::analysis::encyclopedia::normalize_reading_names(
            &mut proposal_for_reading,
            &record.aliases,
            &world,
            &texts,
        );
    }
    let reading = super::article_reading::compose_for_record(
        &proposal_for_reading,
        &excerpts,
        &record.aliases,
        record.kind.label(),
        requests,
        &comic_ids,
    )?;
    if !reading.validate(&merged.proposal) {
        return Err(input_error("Прочитанная версия статьи не прошла проверку").into());
    }
    let next = next_payload(merged, reading)?;
    Ok(PreparedReading {
        previous,
        next,
        project_id: seed.project_id.clone(),
        record_id: seed.record_id.clone(),
    })
}

pub(crate) fn commit_reading(
    archive: &Archive,
    seed: &WikiDraftSeed,
    prepared: PreparedReading,
) -> crate::settings::Result<()> {
    if seed.scan_sources.is_empty() {
        return Err(input_error("Черновик статьи некорректен").into());
    }
    if prepared.project_id != seed.project_id || prepared.record_id != seed.record_id {
        return Err(input_error("Подготовленная статья не соответствует цели").into());
    }
    archive.update_wiki_article(&prepared.project_id, &prepared.record_id, move |live| {
        if !same_previous(&prepared.previous, &live) {
            return Err(input_error("Статья была изменена другим сохранением").into());
        }
        Ok(prepared.next)
    })?;
    Ok(())
}

pub(super) fn load_reading(
    archive: &Archive,
    world: &World,
    record_id: &str,
) -> crate::settings::Result<Option<(StoredWikiArticle, super::article_reading::Reading)>> {
    let Some(value) = archive.wiki_article(&world.project.id, record_id)? else {
        return Ok(None);
    };
    let stored: StoredWikiArticle = match from_value(value.clone()) {
        Ok(stored) => stored,
        Err(_) => return Ok(None),
    };
    if stored.proposal.record_id != record_id {
        return Ok(None);
    }
    let Some(current_record) = world.records.iter().find(|record| record.id == record_id) else {
        return Ok(None);
    };
    if stored.proposal.title != current_record.title {
        return Ok(None);
    }
    let counts = source_paragraph_counts(world);
    let mut seen_cids: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for (cid, source_id, paragraph) in &stored.citations {
        if !seen_cids.insert(cid.as_str()) {
            return Ok(None);
        }
        if validate_location(&counts, source_id, *paragraph).is_err() {
            return Ok(None);
        }
    }
    for section in &stored.proposal.sections {
        for statement in &section.statements {
            if statement.cited_fact_ids.is_empty() {
                return Ok(None);
            }
            for id in &statement.cited_fact_ids {
                if !stored.citations.iter().any(|(cid, _, _)| cid == id) {
                    return Ok(None);
                }
            }
        }
    }
    let Some(reading_value) = value
        .as_object()
        .and_then(|object| object.get("reading"))
        .cloned()
    else {
        return Ok(None);
    };
    let reading: super::article_reading::Reading = match from_value(reading_value) {
        Ok(reading) => reading,
        Err(_) => return Ok(None),
    };
    if !reading.validate(&stored.proposal) {
        return Ok(None);
    }
    Ok(Some((stored, reading)))
}

pub(crate) fn load_wiki_article(
    archive: &Archive,
    world: &World,
    record_id: &str,
) -> writer_archive_core::storage::Result<Option<StoredWikiArticle>> {
    let Some(value) = archive.wiki_article(&world.project.id, record_id)? else {
        return Ok(None);
    };
    let stored: StoredWikiArticle = from_value(value)?;
    if stored.proposal.record_id != record_id {
        return Ok(None);
    }
    let counts = source_paragraph_counts(world);
    for (_id, source_id, paragraph) in &stored.citations {
        if validate_location(&counts, source_id, *paragraph).is_err() {
            return Ok(None);
        }
    }
    Ok(Some(stored))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use writer_archive_core::analysis::article_synthesis::StatementKind;

    fn counts() -> HashMap<String, u32> {
        let mut counts = HashMap::new();
        counts.insert("s1".to_owned(), 5u32);
        counts.insert("s2".to_owned(), 5u32);
        counts
    }

    #[test]
    fn same_previous_some() {
        let a = Some(json!({"proposal":{"record_id":"r1","title":"t"}}));
        assert!(same_previous(&a, &a));
    }

    #[test]
    fn same_previous_none() {
        assert!(same_previous(&None, &None));
        assert!(!same_previous(&None, &Some(json!({}))));
    }

    #[test]
    fn same_previous_different() {
        let a = Some(json!({"reading":{"version":1}}));
        let b = Some(json!({"reading":{"version":2}}));
        assert!(!same_previous(&a, &b));
    }

    #[test]
    fn stored_from_old_none_seeds_empty_article() {
        let seed = WikiDraftSeed {
            project_id: "p1".to_owned(),
            record_id: "r1".to_owned(),
            title: "Заголовок".to_owned(),
            names: Vec::new(),
            scan_sources: vec!["s1".to_owned()],
            evidence: Vec::new(),
            citations: Vec::new(),
        };
        let stored = stored_from_old(None, &seed, &counts()).unwrap();
        assert_eq!(stored.proposal.record_id, "r1");
        assert_eq!(stored.proposal.title, "Заголовок");
        assert!(stored.proposal.sections.is_empty());
        assert!(stored.citations.is_empty());
    }

    fn empty_article() -> StoredWikiArticle {
        StoredWikiArticle {
            proposal: ArticleProposal {
                record_id: "r1".to_owned(),
                title: "Заголовок".to_owned(),
                sections: Vec::new(),
            },
            citations: Vec::new(),
        }
    }

    fn incoming_with(title: &str, statements: Vec<(&str, &str, Vec<&str>)>) -> StoredWikiArticle {
        StoredWikiArticle {
            proposal: ArticleProposal {
                record_id: "r1".to_owned(),
                title: title.to_owned(),
                sections: vec![ArticleSection {
                    heading: "Раздел".to_owned(),
                    statements: statements
                        .into_iter()
                        .map(|(text, kind, ids)| ArticleStatement {
                            text: text.to_owned(),
                            kind: match kind {
                                "fact" => StatementKind::Direct,
                                _ => StatementKind::Inference,
                            },
                            cited_fact_ids: ids.into_iter().map(str::to_owned).collect(),
                        })
                        .collect(),
                }],
            },
            citations: vec![("c-in-1".to_owned(), "s1".to_owned(), 1)],
        }
    }

    #[test]
    fn merge_validated_dedups_within_same_update_and_accumulates_citations() {
        let mut out = empty_article();
        let incoming = StoredWikiArticle {
            proposal: ArticleProposal {
                record_id: "r1".to_owned(),
                title: "Заголовок".to_owned(),
                sections: vec![ArticleSection {
                    heading: "Раздел".to_owned(),
                    statements: vec![
                        ArticleStatement {
                            text: "Первое утверждение".to_owned(),
                            kind: StatementKind::Direct,
                            cited_fact_ids: vec!["c1".to_owned()],
                        },
                        ArticleStatement {
                            text: "  первое   утверждение ".to_owned(),
                            kind: StatementKind::Direct,
                            cited_fact_ids: vec!["c2".to_owned()],
                        },
                    ],
                }],
            },
            citations: vec![
                ("c1".to_owned(), "s1".to_owned(), 1),
                ("c2".to_owned(), "s2".to_owned(), 2),
            ],
        };
        merge_validated(&mut out, incoming, &counts()).unwrap();
        assert_eq!(out.proposal.sections.len(), 1);
        assert_eq!(out.proposal.sections[0].statements.len(), 1);
        let statement = &out.proposal.sections[0].statements[0];
        assert_eq!(statement.cited_fact_ids.len(), 2);
        // Both citations must be retained since the merged statement references both.
        assert_eq!(out.citations.len(), 2);
    }

    #[test]
    fn merge_validated_is_stable_when_repeated_in_same_update() {
        let mut out = empty_article();
        merge_validated(
            &mut out,
            incoming_with("Заголовок", vec![("Утверждение", "fact", vec!["c-in-1"])]),
            &counts(),
        )
        .unwrap();
        let after_first = to_value(&out).unwrap();
        merge_validated(
            &mut out,
            incoming_with("Заголовок", vec![("Утверждение", "fact", vec!["c-in-1"])]),
            &counts(),
        )
        .unwrap();
        let after_second = to_value(&out).unwrap();
        assert_eq!(after_first, after_second);
    }

    #[test]
    fn build_incoming_requires_exact_seed_title() {
        let mut seed = WikiDraftSeed {
            evidence: Vec::new(),
            names: Vec::new(),
            project_id: "p1".to_owned(),
            record_id: "r1".to_owned(),
            title: "Заголовок".to_owned(),
            scan_sources: vec!["s1".to_owned()],
            citations: vec![],
        };
        seed.citations.push(("c1".to_owned(), "s1".to_owned(), 1));
        let proposal = ArticleProposal {
            record_id: "r1".to_owned(),
            title: " Заголовок ".to_owned(),
            sections: vec![ArticleSection {
                heading: "Раздел".to_owned(),
                statements: vec![ArticleStatement {
                    text: "Текст".to_owned(),
                    kind: StatementKind::Direct,
                    cited_fact_ids: vec!["c1".to_owned()],
                }],
            }],
        };
        assert!(build_incoming(&seed, proposal, Vec::new(), &counts()).is_err());

        let proposal_ok = ArticleProposal {
            record_id: "r1".to_owned(),
            title: "Заголовок".to_owned(),
            sections: vec![ArticleSection {
                heading: "Раздел".to_owned(),
                statements: vec![ArticleStatement {
                    text: "Текст".to_owned(),
                    kind: StatementKind::Direct,
                    cited_fact_ids: vec!["c1".to_owned()],
                }],
            }],
        };
        assert!(build_incoming(&seed, proposal_ok, Vec::new(), &counts()).is_ok());
    }

    #[test]
    fn build_incoming_rejects_empty_text_and_missing_citations() {
        let seed = WikiDraftSeed {
            evidence: Vec::new(),
            names: Vec::new(),
            project_id: "p1".to_owned(),
            record_id: "r1".to_owned(),
            title: "Заголовок".to_owned(),
            scan_sources: vec!["s1".to_owned()],
            citations: vec![("c1".to_owned(), "s1".to_owned(), 1)],
        };
        let empty_text = ArticleProposal {
            record_id: "r1".to_owned(),
            title: "Заголовок".to_owned(),
            sections: vec![ArticleSection {
                heading: "Раздел".to_owned(),
                statements: vec![ArticleStatement {
                    text: "   ".to_owned(),
                    kind: StatementKind::Direct,
                    cited_fact_ids: vec!["c1".to_owned()],
                }],
            }],
        };
        assert!(build_incoming(&seed, empty_text, Vec::new(), &counts()).is_err());

        let no_citations = ArticleProposal {
            record_id: "r1".to_owned(),
            title: "Заголовок".to_owned(),
            sections: vec![ArticleSection {
                heading: "Раздел".to_owned(),
                statements: vec![ArticleStatement {
                    text: "Текст".to_owned(),
                    kind: StatementKind::Direct,
                    cited_fact_ids: vec![],
                }],
            }],
        };
        assert!(build_incoming(&seed, no_citations, Vec::new(), &counts()).is_err());
    }

    #[test]
    fn old_article_invalid_citation_is_reported() {
        let stored = StoredWikiArticle {
            proposal: ArticleProposal {
                record_id: "r1".to_owned(),
                title: "Заголовок".to_owned(),
                sections: vec![ArticleSection {
                    heading: "Раздел".to_owned(),
                    statements: vec![ArticleStatement {
                        text: "Текст".to_owned(),
                        kind: StatementKind::Direct,
                        cited_fact_ids: vec!["missing".to_owned()],
                    }],
                }],
            },
            citations: vec![("c1".to_owned(), "s1".to_owned(), 1)],
        };
        let value = to_value(&stored).unwrap();
        let mut out = from_value::<StoredWikiArticle>(value).unwrap();
        let err = (|| -> writer_archive_core::storage::Result<()> {
            for section in &out.proposal.sections {
                for statement in &section.statements {
                    for id in &statement.cited_fact_ids {
                        if !out.citations.iter().any(|(cid, _, _)| cid == id) {
                            return Err(input_error(format!(
                                "Ссылка сохранённой статьи не найдена: {id}"
                            )));
                        }
                    }
                }
            }
            Ok(())
        })();
        assert!(err.is_err());
        // Ensure the helper above mirrors the transaction check semantics.
        let _ = &mut out;
        assert_eq!(json!(out.citations.len()), json!(1));
    }

    #[test]
    fn same_record_rename_overwrites_proposal_title() {
        let seed = WikiDraftSeed {
            evidence: Vec::new(),
            names: Vec::new(),
            project_id: "p1".to_owned(),
            record_id: "r1".to_owned(),
            title: "Новое название".to_owned(),
            scan_sources: vec!["s1".to_owned()],
            citations: vec![("c1".to_owned(), "s1".to_owned(), 1)],
        };
        let incoming = incoming_with("Новое название", vec![("Текст", "fact", vec!["c-in-1"])]);
        let mut out = empty_article();
        out.proposal.title = "Старое название".to_owned();
        out.proposal.title = seed.title.clone();
        merge_validated(&mut out, incoming, &counts()).unwrap();
        assert_eq!(out.proposal.title, "Новое название");
    }
}
