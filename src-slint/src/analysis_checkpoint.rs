use crate::settings::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{cell::Cell, fs, path::Path};
use writer_archive_core::analysis::PromptStage;

const DATABASE: &str = "analysis-checkpoints.db";
pub const UNAVAILABLE: &str = "Не удалось сохранить прогресс анализа. Разбор продолжен.";

pub struct AnalysisCheckpoint {
    db: Connection,
    project: String,
    job: [u8; 32],
    failed: Cell<bool>,
    replayed: Cell<usize>,
}

pub struct CheckpointKey {
    payload: Payload,
    stage: PromptStage,
    digest: [u8; 32],
}

enum Payload {
    Standard,
    Findings,
    Verification,
    Relations,
    Questions,
    Comic,
    ComicPanels,
}
impl CheckpointKey {
    fn accepts(&self, value: &Value) -> bool {
        match self.payload {
            Payload::Standard => valid(self.stage, value),
            Payload::Findings => value["world"]["facts"].is_array(),
            Payload::Verification => {
                value["world"]["reject"].is_array() && value["world"]["uncertain"].is_array()
            }
            Payload::Questions => value["world"]["issues"].is_array(),
            Payload::Relations => value["world"]["decisions"].is_array(),
            Payload::Comic => value["regions"].is_array(),
            Payload::ComicPanels => value["panels"].is_array(),
        }
    }

    pub fn new(stage: PromptStage, prompt: &str, input: &Value, schema: &Value) -> Result<Self> {
        let digest = fingerprint(&[
            stage.title().as_bytes(),
            prompt.as_bytes(),
            &serde_json::to_vec(input)?,
            &serde_json::to_vec(schema)?,
        ]);
        let payload = if schema["comic"] == 2 {
            Payload::ComicPanels
        } else if schema["comic"] == 1 {
            Payload::Comic
        } else if schema["world"] == 1 {
            if input.get("candidates").is_some() {
                Payload::Verification
            } else if input.get("check").is_some() {
                Payload::Questions
            } else if input.get("relation_candidates").is_some() {
                Payload::Relations
            } else {
                Payload::Findings
            }
        } else {
            Payload::Standard
        };
        Ok(Self {
            stage,
            digest,
            payload,
        })
    }
}

impl AnalysisCheckpoint {
    pub fn open(folder: &Path, project: &str, body: &str, settings: &Value) -> Result<Self> {
        let job = fingerprint(&[
            b"1",
            env!("CARGO_PKG_VERSION").as_bytes(),
            body.as_bytes(),
            &serde_json::to_vec(settings)?,
        ]);
        let db = Connection::open(folder.join(DATABASE))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS responses (
                project TEXT NOT NULL, job BLOB NOT NULL, request BLOB NOT NULL,
                response TEXT NOT NULL, PRIMARY KEY (project, job, request)
            ) WITHOUT ROWID;",
        )?;
        db.execute(
            "DELETE FROM responses WHERE project = ?1 AND job <> ?2",
            params![project, job.as_slice()],
        )?;
        Ok(Self {
            db,
            project: project.into(),
            job,
            failed: Cell::new(false),
            replayed: Cell::new(0),
        })
    }

    pub fn clear(folder: &Path, project: &str) -> Result<()> {
        let path = folder.join(DATABASE);
        if path.try_exists()? {
            let db = Connection::open(path)?;
            db.execute("DELETE FROM responses WHERE project = ?1", [project])?;
        }
        Ok(())
    }

    pub fn failed(&self) -> bool {
        self.failed.get()
    }

    pub fn replayed(&self) -> usize {
        self.replayed.get()
    }

    pub fn complete(
        &self,
        stage: PromptStage,
        prompt: &str,
        input: &Value,
        schema: &Value,
        run: impl FnOnce() -> Result<Value>,
    ) -> Result<Value> {
        let request = CheckpointKey::new(stage, prompt, input, schema)?;
        if let Some(answer) = self.load(&request) {
            return Ok(answer);
        }
        let answer = run()?;
        self.save(&request, &answer);
        Ok(answer)
    }

    pub fn load(&self, request: &CheckpointKey) -> Option<Value> {
        if self.failed.get() {
            return None;
        }
        match self.read(&request.digest) {
            Ok(Some(answer)) if request.accepts(&answer) => {
                self.replayed.set(self.replayed.get() + 1);
                Some(answer)
            }
            Ok(_) => None,
            Err(_) => {
                self.failed.set(true);
                None
            }
        }
    }

    pub fn save(&self, request: &CheckpointKey, answer: &Value) {
        if !self.failed.get() && request.accepts(answer) {
            let saved = self.db.execute(
                "INSERT OR REPLACE INTO responses (project, job, request, response)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    self.project,
                    self.job.as_slice(),
                    request.digest.as_slice(),
                    answer.to_string()
                ],
            );
            if saved.is_err() {
                self.failed.set(true);
            }
        }
    }

    fn read(&self, request: &[u8; 32]) -> Result<Option<Value>> {
        let response: Option<String> = self
            .db
            .query_row(
                "SELECT response FROM responses WHERE project = ?1 AND job = ?2 AND request = ?3",
                params![self.project, self.job.as_slice(), request.as_slice()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(response.and_then(|response| serde_json::from_str(&response).ok()))
    }
}

pub fn file_identity(path: &Path) -> Value {
    let metadata = fs::metadata(path).ok();
    json!({
        "size": metadata.as_ref().map(fs::Metadata::len),
        "modified": metadata.and_then(|metadata| metadata.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
    })
}

fn fingerprint(fields: &[&[u8]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for field in fields {
        hash.update((field.len() as u64).to_le_bytes());
        hash.update(field);
    }
    hash.finalize().into()
}

fn valid(stage: PromptStage, answer: &Value) -> bool {
    let lists: &[&str] = match stage {
        PromptStage::Catalog => &["cards"],
        PromptStage::Chronology => &["events", "relations"],
        PromptStage::Review => &["decisions"],
    };
    lists.iter().all(|field| answer[*field].is_array())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_only_matching_completed_requests_after_reopening() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        let stage = PromptStage::Catalog;
        let settings = json!({"model":"one"});
        let data = json!({"paragraphs":["First paragraph."]});
        let schema = json!({"type":"object"});
        let answer = json!({"cards":[]});
        let checkpoint = AnalysisCheckpoint::open(path, "project", "book", &settings)?;
        assert_eq!(
            checkpoint.complete(stage, "prompt", &data, &schema, || Ok(answer.clone()))?,
            answer
        );
        assert!(checkpoint
            .complete(stage, "error", &data, &schema, || Err(
                "request failed".into()
            ))
            .is_err());
        checkpoint.complete(stage, "wrong shape", &data, &schema, || Ok(json!({})))?;
        drop(checkpoint);

        let checkpoint = AnalysisCheckpoint::open(path, "project", "book", &settings)?;
        assert_eq!(
            checkpoint.complete(stage, "prompt", &data, &schema, || panic!(
                "duplicate request"
            ))?,
            answer
        );
        for prompt in ["new prompt", "error", "wrong shape"] {
            assert!(checkpoint
                .complete(stage, prompt, &data, &schema, || Err("cache miss".into()))
                .is_err());
        }
        drop(checkpoint);

        let checkpoint =
            AnalysisCheckpoint::open(path, "project", "book", &json!({"model":"two"}))?;
        assert!(checkpoint
            .complete(stage, "prompt", &data, &schema, || Err(
                "different model".into()
            ))
            .is_err());
        checkpoint.complete(stage, "prompt", &data, &schema, || Ok(answer))?;
        drop(checkpoint);
        AnalysisCheckpoint::clear(path, "project")?;
        let checkpoint =
            AnalysisCheckpoint::open(path, "project", "book", &json!({"model":"two"}))?;
        assert!(checkpoint
            .complete(stage, "prompt", &data, &schema, || Err("cleared".into()))
            .is_err());
        Ok(())
    }

    #[test]
    fn prompt_overrides_change_the_cached_job() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        let stage = PromptStage::Catalog;
        let data = json!({"paragraphs":["First paragraph."]});
        let schema = json!({"type":"object"});
        let old_answer = json!({"cards":[{"title":"old"}]});
        let old_checkpoint = AnalysisCheckpoint::open(
            path,
            "project",
            "book",
            &json!({"model":"same", "prompt_overrides":{"catalog":"old prompt"}}),
        )?;
        old_checkpoint.complete(stage, "prompt", &data, &schema, || Ok(old_answer.clone()))?;
        drop(old_checkpoint);

        let new_answer = json!({"cards":[{"title":"new"}]});
        let new_checkpoint = AnalysisCheckpoint::open(
            path,
            "project",
            "book",
            &json!({"model":"same", "prompt_overrides":{"catalog":"new prompt"}}),
        )?;
        assert_eq!(
            new_checkpoint.complete(stage, "prompt", &data, &schema, || Ok(new_answer.clone()))?,
            new_answer
        );
        drop(new_checkpoint);

        let replay = AnalysisCheckpoint::open(
            path,
            "project",
            "book",
            &json!({"model":"same", "prompt_overrides":{"catalog":"new prompt"}}),
        )?;
        assert_eq!(
            replay.complete(stage, "prompt", &data, &schema, || panic!(
                "unexpected recompute"
            ))?,
            new_answer
        );
        Ok(())
    }
}
