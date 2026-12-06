use crate::{
    analysis::{pipeline::AnalysisDraft, AppliedAnalysis, ReviewedAnalysis},
    storage::{invalid, Archive, Result},
};
use rusqlite::{params, Transaction};
use std::collections::{HashMap, HashSet};

pub struct SavedDraft {
    pub id: String,
    pub title: String,
    pub body: String,
    pub source_id: Option<String>,
    pub draft: AnalysisDraft,
    pub excluded: HashSet<String>,
    pub saved: HashSet<String>,
    pub resolved: HashMap<String, String>,
}

impl Archive {
    pub fn analysis_drafts(&self, project: &str) -> Result<Vec<(String, String)>> {
        let db = self.connection(project)?;
        let mut query = db.prepare(
            "SELECT id, title || ' · ' || substr(created_at,1,19)
            FROM analysis_drafts ORDER BY rowid DESC",
        )?;
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn analysis_draft(&self, project: &str, id: &str) -> Result<SavedDraft> {
        let db = self.connection(project)?;
        let (title, body, source_id, payload, excluded, saved, resolved): (
            _,
            _,
            _,
            String,
            String,
            String,
            String,
        ) = db.query_row(
            "SELECT title,body,source_id,payload,excluded,saved,resolved
                FROM analysis_drafts WHERE id=?1",
            [id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )?;
        let draft: AnalysisDraft = serde_json::from_str(&payload)?;
        if draft
            .packet
            .records
            .iter()
            .any(|record| record.evidence.is_empty())
        {
            return Err(invalid("Черновик анализа повреждён."));
        }
        Ok(SavedDraft {
            id: id.into(),
            title,
            body,
            source_id,
            draft,
            excluded: serde_json::from_str(&excluded)?,
            saved: serde_json::from_str(&saved)?,
            resolved: serde_json::from_str(&resolved)?,
        })
    }

    pub fn create_analysis_draft(&self, project: &str, item: &SavedDraft) -> Result<()> {
        self.connection(project)?.execute(
            "INSERT INTO analysis_drafts (id,title,body,source_id,payload,excluded) VALUES (?1,?2,?3,?4,?5,?6)",
            params![item.id, item.title, item.body, item.source_id, serde_json::to_string(&item.draft)?,
                serde_json::to_string(&item.excluded)?],
        )?;
        Ok(())
    }

    pub fn set_analysis_excluded(
        &self,
        project: &str,
        id: &str,
        keys: &HashSet<String>,
    ) -> Result<()> {
        if self.connection(project)?.execute(
            "UPDATE analysis_drafts SET excluded=?2 WHERE id=?1",
            params![id, serde_json::to_string(keys)?],
        )? != 1
        {
            return Err(invalid("Черновик анализа не найден."));
        }
        Ok(())
    }

    pub fn delete_analysis_draft(&self, project: &str, id: &str) -> Result<()> {
        self.connection(project)?
            .execute("DELETE FROM analysis_drafts WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn apply_analysis_draft(
        &self,
        project: &str,
        item: &SavedDraft,
        reviewed: ReviewedAnalysis,
        keys: &HashSet<String>,
    ) -> Result<AppliedAnalysis> {
        // The text of a pasted draft is normalized the same way as its first saved source.
        let body = item
            .body
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .trim()
            .to_owned();
        self.store_analysis(
            project,
            item.title.clone(),
            body,
            reviewed,
            true,
            item.source_id.as_deref(),
            Some((&item.id, keys)),
        )
    }
}

pub(crate) fn record_save(
    tx: &Transaction<'_>,
    id: &str,
    source: &str,
    keys: &HashSet<String>,
    ids: &HashMap<String, String>,
) -> Result<()> {
    let (saved, resolved): (String, String) = tx.query_row(
        "SELECT saved,resolved FROM analysis_drafts WHERE id=?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut saved: HashSet<String> = serde_json::from_str(&saved)?;
    if !saved.is_disjoint(keys) {
        return Err(invalid("Черновик уже изменён. Откройте его заново."));
    }
    let mut resolved: HashMap<String, String> = serde_json::from_str(&resolved)?;
    saved.extend(keys.iter().cloned());
    resolved.extend(ids.clone());
    tx.execute(
        "UPDATE analysis_drafts SET source_id=?2,saved=?3,resolved=?4 WHERE id=?1",
        params![
            id,
            source,
            serde_json::to_string(&saved)?,
            serde_json::to_string(&resolved)?
        ],
    )?;
    Ok(())
}
