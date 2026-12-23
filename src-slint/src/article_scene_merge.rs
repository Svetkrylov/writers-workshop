use super::*;
use writer_archive_core::analysis::article_synthesis::{
    ArticleSection, ArticleStatement, StatementKind,
};

pub(super) fn commit(
    scenes: &[Scene],
    candidates: Vec<Candidate>,
    proposal: &mut ArticleProposal,
    citations: &mut Vec<WikiCitation>,
) -> crate::settings::Result<()> {
    let mut seen: HashSet<String> = proposal
        .sections
        .iter()
        .flat_map(|section| section.statements.iter())
        .map(|statement| normalize(&statement.text))
        .collect();
    let mut new_statements = Vec::new();
    let mut new_citations: Vec<WikiCitation> = Vec::new();
    let mut new_fact_ids: HashSet<String> = HashSet::new();
    let mut verified: Vec<VerifiedFact> = Vec::new();
    for candidate in candidates {
        let Some(scene) = candidate
            .scene
            .checked_sub(1)
            .and_then(|index| scenes.get(index))
        else {
            return Err(format!("scene {} is outside the provided scenes", candidate.scene).into());
        };
        let normalized = normalize(&candidate.text);
        if !seen.insert(normalized) {
            continue;
        }
        let mut numbers: Vec<u32> = std::iter::once(candidate.anchor)
            .chain(candidate.refs.iter().copied())
            .collect();
        numbers.sort_unstable();
        numbers.dedup();
        let mut cited_fact_ids = Vec::new();
        for n in numbers {
            if !scene.frames.iter().any(|frame| frame.n == n) {
                return Err(
                    format!("frame {} does not belong to scene {}", n, candidate.scene).into(),
                );
            }
            let id = format!("scene-{}-{}", candidate.scene, n);
            if let Some(existing) = citations
                .iter()
                .find(|citation| citation.0 == id)
                .or_else(|| new_citations.iter().find(|citation| citation.0 == id))
            {
                if existing.1 != scene.source || existing.2 != n {
                    return Err(
                        format!("citation {} does not match scene source and frame", id).into(),
                    );
                }
            } else {
                new_citations.push((id.clone(), scene.source.clone(), n));
            }
            cited_fact_ids.push(id.clone());
            if new_fact_ids.insert(id.clone()) {
                verified.push(VerifiedFact {
                    fact_id: id.clone(),
                    episode_key: format!("{}#{}", scene.source, scene.episode),
                });
            }
        }
        new_statements.push(ArticleStatement {
            kind: StatementKind::Direct,
            text: candidate.text,
            cited_fact_ids,
        });
    }
    if new_statements.is_empty() {
        return Ok(());
    }
    let extra = ArticleProposal {
        record_id: proposal.record_id.clone(),
        title: proposal.title.clone(),
        sections: vec![ArticleSection {
            heading: SECTION_HEADING.to_string(),
            statements: new_statements,
        }],
    };
    extra
        .validate(&proposal.record_id, &verified)
        .map_err(|e| format!("article scene section validation failed: {e:?}"))?;
    proposal.sections.extend(extra.sections);
    citations.extend(new_citations);
    Ok(())
}
