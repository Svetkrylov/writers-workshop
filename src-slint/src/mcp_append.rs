use super::*;
use crate::world::article_reading::{overview::Highlight, Paragraph, Reading, TOPICS};
use writer_archive_core::storage::Error::Input;

pub(super) fn append(
    archive: &Archive,
    pid: &str,
    record_id: &str,
    addition: ArticleProposal,
    incoming: Vec<WikiCitation>,
) -> R<ArticleProposal> {
    let value = archive.update_wiki_article(pid, record_id, move |old| {
        let (mut proposal, mut citations, mut reading): (
            ArticleProposal,
            Vec<WikiCitation>,
            Option<Reading>,
        ) = match old {
            None => (
                ArticleProposal {
                    record_id: record_id.into(),
                    title: addition.title.clone(),
                    sections: vec![],
                },
                vec![],
                None,
            ),
            Some(v) => {
                let p = serde_json::from_value(v["proposal"].clone())?;
                let c = serde_json::from_value(v["citations"].clone())?;
                let r = match v.get("reading") {
                    Some(x) if !x.is_null() => Some(serde_json::from_value(x.clone())?),
                    _ => None,
                };
                (p, c, r)
            }
        };
        if proposal.record_id != record_id || proposal.title != addition.title {
            return Err(Input("record or title mismatch".into()));
        }
        if let Some(r) = &reading {
            if !r.validate(&proposal) {
                return Err(Input("invalid reading".into()));
            }
        }
        let is_new = proposal.sections.is_empty();
        if is_new
            && !addition.sections.is_empty()
            && addition.sections.iter().all(|s| {
                let h = s.heading.trim().to_lowercase();
                TOPICS.iter().skip(1).any(|t| t.to_lowercase() == h)
            })
        {
            reading = Some(Reading {
                overview: vec![],
                prose: vec![],
                review: vec![],
                paragraphs: vec![],
            });
        }
        let mut i: usize = proposal
            .sections
            .iter()
            .flat_map(|s| s.statements.iter())
            .count();
        for section in addition.sections {
            if section.heading.trim().is_empty() {
                continue;
            }
            let mut extra = ArticleSection {
                heading: section.heading.clone(),
                statements: vec![],
            };
            for mut st in section.statements {
                for cid in &mut st.cited_fact_ids {
                    let (_, src, n) = incoming
                        .iter()
                        .find(|t| t.0 == *cid)
                        .ok_or_else(|| Input("unknown citation".into()))?;
                    let new_id = match citations.iter().find(|(_, s, p)| s == src && *p == *n) {
                        Some((id, _, _)) => id.clone(),
                        None => {
                            let id = format!("c{}", uuid::Uuid::new_v4());
                            citations.push((id.clone(), src.clone(), *n));
                            id
                        }
                    };
                    *cid = new_id;
                }
                let norm = |s: &str| s.split_whitespace().collect::<String>().to_lowercase();
                let target = norm(&st.text);
                let existing = proposal
                    .sections
                    .iter_mut()
                    .flat_map(|s| s.statements.iter_mut())
                    .chain(extra.statements.iter_mut())
                    .find(|x| x.kind == StatementKind::Direct && norm(&x.text) == target);
                if let Some(x) = existing {
                    for cid in st.cited_fact_ids {
                        if !x.cited_fact_ids.contains(&cid) {
                            x.cited_fact_ids.push(cid);
                        }
                    }
                    continue;
                }
                i += 1;
                if let Some(r) = reading.as_mut() {
                    let h = section.heading.trim().to_lowercase();
                    let topic = TOPICS
                        .iter()
                        .position(|x| x.to_lowercase() == h)
                        .filter(|t| *t != 0)
                        .unwrap_or(9);
                    r.paragraphs.push(Paragraph {
                        topic,
                        text: st.text.clone(),
                        units: vec![i],
                    });
                    r.prose.push(Highlight {
                        topic,
                        text: st.text.clone(),
                        title: String::new(),
                        fact: String::new(),
                        inference: false,
                        units: vec![i],
                    });
                }
                extra.statements.push(st);
            }
            if !extra.statements.is_empty() {
                proposal.sections.push(extra);
            }
        }
        let mut value = serde_json::Map::new();
        value.insert("proposal".into(), json!(proposal));
        value.insert("citations".into(), json!(citations));
        if let Some(r) = reading {
            if !r.validate(&proposal) {
                return Err(Input("invalid reading".into()));
            }
            value.insert("reading".into(), json!(r));
        }
        Ok(serde_json::Value::Object(value))
    })?;
    Ok(serde_json::from_value(value["proposal"].clone())?)
}
