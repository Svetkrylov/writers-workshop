use crate::settings::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const DATABASE: &str = "article-replay.db";
const SCHEMA: &str = "article-replay-1";
const MAX_RESPONSE_BYTES: i64 = 8 * 1024 * 1024;
const MAX_RESPONSE_USIZE: usize = 8 * 1024 * 1024;
const RETENTION_DAYS: i64 = 30;
const LIST_FIELDS: [&str; 9] = [
    "items",
    "paragraphs",
    "sections",
    "statements",
    "decisions",
    "facts",
    "edits",
    "ids",
    "repairs",
];

pub(crate) struct ArticleCache {
    db: Mutex<Connection>,
    project: String,
    record: String,
    scope: [u8; 32],
    refresh: bool,
    hits: AtomicUsize,
}

pub(crate) fn open(
    folder: &Path,
    project: &str,
    record: &str,
    settings: &Value,
    refresh: bool,
) -> Option<ArticleCache> {
    let settings = serde_json::to_vec(settings).ok()?;
    let scope = fingerprint(&[
        SCHEMA.as_bytes(),
        env!("CARGO_PKG_VERSION").as_bytes(),
        &settings,
    ]);
    let db = Connection::open(folder.join(DATABASE)).ok()?;
    db.busy_timeout(Duration::from_millis(400)).ok()?;
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS responses (
            scope BLOB NOT NULL, project TEXT NOT NULL, record TEXT NOT NULL,
            request BLOB NOT NULL, response TEXT NOT NULL, checksum BLOB NOT NULL,
            created INTEGER NOT NULL,
            PRIMARY KEY (scope, project, record, request)
         ) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS responses_age ON responses (created);",
    )
    .ok()?;
    let now = now();
    let _ = db.execute(
        "DELETE FROM responses WHERE created < ?1",
        params![now - RETENTION_DAYS * 86400],
    );
    if refresh
        && db
            .execute(
                "DELETE FROM responses WHERE project = ?1 AND record = ?2",
                params![project, record],
            )
            .is_err()
    {
        return None;
    }
    Some(ArticleCache {
        db: Mutex::new(db),
        project: project.into(),
        record: record.into(),
        scope,
        refresh,
        hits: AtomicUsize::new(0),
    })
}

impl ArticleCache {
    pub(crate) fn complete(
        &self,
        prompt: &str,
        payload: Value,
        send: impl FnOnce(Value) -> Result<Value>,
    ) -> Result<Value> {
        let request = self.request_key(prompt, &payload);
        if !self.refresh {
            if let Some(answer) = self.load(&request) {
                self.hits.fetch_add(1, Ordering::Relaxed);
                return Ok(answer);
            }
        }
        let answer = send(payload)?;
        self.store(&request, &answer);
        Ok(answer)
    }

    pub(crate) fn hits(&self) -> usize {
        self.hits.load(Ordering::Relaxed)
    }

    fn request_key(&self, prompt: &str, payload: &Value) -> [u8; 32] {
        let payload = payload.to_string();
        fingerprint(&[prompt.as_bytes(), payload.as_bytes()])
    }

    fn load(&self, request: &[u8; 32]) -> Option<Value> {
        let raw = {
            let db = self.db.lock().ok()?;
            db.query_row(
                "SELECT response, checksum FROM responses
                 WHERE scope = ?1 AND project = ?2 AND record = ?3 AND request = ?4
                   AND length(CAST(response AS BLOB)) <= ?5",
                params![
                    self.scope.as_slice(),
                    self.project,
                    self.record,
                    request.as_slice(),
                    MAX_RESPONSE_BYTES
                ],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )
            .optional()
            .ok()
            .flatten()?
        };
        let (raw, checksum) = raw;
        if raw.len() > MAX_RESPONSE_USIZE
            || checksum.as_slice() != fingerprint(&[request.as_slice(), raw.as_bytes()]).as_slice()
        {
            self.drop_row(request);
            return None;
        }
        match serde_json::from_str::<Value>(&raw) {
            Ok(answer) if savable(&answer) => Some(answer),
            _ => {
                self.drop_row(request);
                None
            }
        }
    }

    fn drop_row(&self, request: &[u8; 32]) {
        if let Ok(db) = self.db.lock() {
            let _ = db.execute(
                "DELETE FROM responses WHERE scope = ?1 AND project = ?2 AND record = ?3 AND request = ?4",
                params![self.scope.as_slice(), self.project, self.record, request.as_slice()],
            );
        }
    }

    fn store(&self, request: &[u8; 32], answer: &Value) {
        if !savable(answer) {
            return;
        }
        let Ok(raw) = serde_json::to_string(answer) else {
            return;
        };
        if raw.len() > MAX_RESPONSE_USIZE {
            return;
        }
        let checksum = fingerprint(&[request.as_slice(), raw.as_bytes()]);
        let now = now();
        let Ok(db) = self.db.lock() else { return };
        let _ = db.execute(
            "INSERT INTO responses (scope, project, record, request, response, checksum, created)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (scope, project, record, request) DO UPDATE SET
               response = excluded.response, checksum = excluded.checksum,
               created = excluded.created",
            params![
                self.scope.as_slice(),
                self.project,
                self.record,
                request.as_slice(),
                raw,
                checksum.as_slice(),
                now
            ],
        );
    }
}

pub(crate) fn clear_project(folder: &Path, project: &str) {
    let path = folder.join(DATABASE);
    if !path.exists() {
        return;
    }
    let Ok(db) = Connection::open(path) else {
        return;
    };
    let _ = db.busy_timeout(Duration::from_millis(400));
    let _ = db.execute("DELETE FROM responses WHERE project = ?1", params![project]);
}

fn fingerprint(fields: &[&[u8]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for field in fields {
        hash.update((field.len() as u64).to_le_bytes());
        hash.update(field);
    }
    hash.finalize().into()
}

fn savable(answer: &Value) -> bool {
    let Some(object) = answer.as_object() else {
        return false;
    };
    if object.is_empty() || object.contains_key("error") {
        return false;
    }
    if let Some(text) = object.get("text") {
        let non_empty = text.as_str().is_some_and(|text| !text.trim().is_empty());
        let units_ok = object
            .get("units")
            .and_then(Value::as_array)
            .is_some_and(|units| !units.is_empty());
        if non_empty && units_ok {
            return true;
        }
    }
    if object.len() == 1
        && ["facts", "edits"].iter().any(|field| {
            object
                .get(*field)
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
        })
    {
        return true;
    }
    const PORTRAIT_FIELDS: [&str; 10] = [
        "confirmed",
        "same_subject",
        "independent_episodes",
        "extra_units",
        "real_improvement",
        "no_repeat",
        "replace_ok",
        "no_loss",
        "fact_direct",
        "fact_fit",
    ];
    if object.len() == PORTRAIT_FIELDS.len()
        && PORTRAIT_FIELDS
            .iter()
            .all(|field| object.get(*field).and_then(Value::as_bool).is_some())
    {
        return true;
    }
    LIST_FIELDS.iter().any(|field| {
        object
            .get(*field)
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty())
    })
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    fn settings(n: u32) -> Value {
        json!({"temperature": n, "max_tokens": 100})
    }

    fn object(text: &str) -> Value {
        json!({"text": text, "units": [1, 2]})
    }

    fn send(answer: Value) -> impl FnOnce(Value) -> Result<Value> {
        move |_| Ok(answer)
    }

    #[test]
    fn replays_after_reopen_and_isolates_scopes() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let cache = open(path, "p1", "r1", &settings(1), false).unwrap();
        let answer = object("hello");
        cache
            .complete("prompt", json!({}), send(answer.clone()))
            .unwrap();
        assert_eq!(cache.hits(), 0);
        drop(cache);

        let cache = open(path, "p1", "r1", &settings(1), false).unwrap();
        let got = cache
            .complete("prompt", json!({}), |_| Err("network error".into()))
            .unwrap();
        assert_eq!(got, answer);
        assert_eq!(cache.hits(), 1);
        drop(cache);

        let cache = open(path, "p1", "r2", &settings(1), false).unwrap();
        cache
            .complete("prompt", json!({}), send(object("other record")))
            .unwrap();
        assert_eq!(cache.hits(), 0);
        drop(cache);

        let cache = open(path, "p2", "r1", &settings(1), false).unwrap();
        cache
            .complete("prompt", json!({}), send(object("other project")))
            .unwrap();
        assert_eq!(cache.hits(), 0);
        drop(cache);

        let cache = open(path, "p1", "r1", &settings(2), false).unwrap();
        cache
            .complete("prompt", json!({}), send(object("other settings")))
            .unwrap();
        assert_eq!(cache.hits(), 0);
        drop(cache);

        let cache = open(path, "p1", "r1", &settings(1), false).unwrap();
        cache
            .complete("other prompt", json!({}), send(object("other prompt")))
            .unwrap();
        assert_eq!(cache.hits(), 0);
        drop(cache);

        let cache = open(path, "p1", "r1", &settings(1), false).unwrap();
        cache
            .complete("prompt", json!({"x": 1}), send(object("other payload")))
            .unwrap();
        assert_eq!(cache.hits(), 0);
    }

    #[test]
    fn max_tokens_affects_scope() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let a = json!({"max_tokens": 100});
        let b = json!({"max_tokens": 200});
        let cache = open(path, "p", "r", &a, false).unwrap();
        cache
            .complete("prompt", json!({}), send(object("one")))
            .unwrap();
        drop(cache);
        let cache = open(path, "p", "r", &b, false).unwrap();
        cache
            .complete("prompt", json!({}), send(object("two")))
            .unwrap();
        assert_eq!(cache.hits(), 0);
        drop(cache);
        let cache = open(path, "p", "r", &a, false).unwrap();
        let got = cache
            .complete("prompt", json!({}), |_| Err("bad".into()))
            .unwrap();
        assert_eq!(got, object("one"));
        assert_eq!(cache.hits(), 1);
    }

    #[test]
    fn errors_are_not_stored_and_network_error_propagates() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let cache = open(path, "p", "r", &settings(1), false).unwrap();
        assert!(cache
            .complete("prompt", json!({}), |_| Err("network error".into()))
            .is_err());
        assert_eq!(cache.hits(), 0);
        cache
            .complete("prompt", json!({}), send(object("recovered")))
            .unwrap();
        let got = cache
            .complete("prompt", json!({}), |_| Err("should not send".into()))
            .unwrap();
        assert_eq!(got, object("recovered"));
        assert_eq!(cache.hits(), 1);
    }

    #[test]
    fn refresh_ignores_existing_and_overwrites() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let cache = open(path, "p", "r", &settings(1), false).unwrap();
        cache
            .complete("prompt", json!({}), send(object("old")))
            .unwrap();
        drop(cache);

        let cache = open(path, "p", "r", &settings(1), true).unwrap();
        cache
            .complete("prompt", json!({}), send(object("new")))
            .unwrap();
        assert_eq!(cache.hits(), 0);
        drop(cache);

        let cache = open(path, "p", "r", &settings(1), false).unwrap();
        let got = cache
            .complete("prompt", json!({}), |_| Err("bad".into()))
            .unwrap();
        assert_eq!(got, object("new"));
        assert_eq!(cache.hits(), 1);
    }

    #[test]
    fn clear_project_removes_only_that_project() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let cache = open(path, "p1", "r", &settings(1), false).unwrap();
        cache
            .complete("prompt", json!({}), send(object("one")))
            .unwrap();
        drop(cache);
        let cache = open(path, "p2", "r", &settings(1), false).unwrap();
        cache
            .complete("prompt", json!({}), send(object("two")))
            .unwrap();
        drop(cache);

        clear_project(path, "p1");

        let cache = open(path, "p1", "r", &settings(1), false).unwrap();
        cache
            .complete("prompt", json!({}), send(object("fresh")))
            .unwrap();
        assert_eq!(cache.hits(), 0);
        drop(cache);

        let cache = open(path, "p2", "r", &settings(1), false).unwrap();
        let got = cache
            .complete("prompt", json!({}), |_| Err("bad".into()))
            .unwrap();
        assert_eq!(got, object("two"));
        assert_eq!(cache.hits(), 1);
    }

    #[test]
    fn clear_project_without_database_creates_nothing() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        clear_project(path, "p1");
        assert!(!path.join(DATABASE).exists());
    }

    #[test]
    fn savable_rejects_strings_arrays_empty_and_error() {
        assert!(!savable(&json!("text")));
        assert!(!savable(&json!([])));
        assert!(!savable(&json!({})));
        assert!(!savable(&json!({"error": "boom"})));
        assert!(!savable(&json!({"text": "", "units": [1]})));
        assert!(!savable(&json!({"text": "x", "units": []})));
        assert!(!savable(&json!({"text": "x"})));
        assert!(!savable(&json!([{"error": "x"}])));
        assert!(savable(&json!({"text": "x", "units": [1], "topic": 7})));
        assert!(savable(&json!(
            {"title": "", "text": "...", "units": [1, 2], "topic": 7, "inference": false, "fact": ""}
        )));
        assert!(savable(&json!({"items": [1]})));
        assert!(savable(&json!({"facts": []})));
        assert!(!savable(&json!({"items": []})));
        assert!(savable(&json!({"facts": []})));
        assert!(savable(&json!({"edits": []})));
        assert!(!savable(&json!({"error": "bad", "facts": []})));
        assert!(!savable(&json!({"items": []})));
        assert!(!savable(&json!({"decisions": []})));
    }

    #[test]
    fn savable_caches_only_exact_boolean_portrait() {
        let portrait = |value: Value| {
            json!({
                "confirmed": value,
                "same_subject": value,
                "independent_episodes": value,
                "extra_units": value,
                "real_improvement": value,
                "no_repeat": value,
                "replace_ok": value,
                "no_loss": value,
                "fact_direct": value,
                "fact_fit": value
            })
        };
        assert!(savable(&json!({
            "confirmed": true,
            "same_subject": true,
            "independent_episodes": false,
            "extra_units": true,
            "real_improvement": false,
            "no_repeat": true,
            "replace_ok": false,
            "no_loss": true,
            "fact_direct": false,
            "fact_fit": true
        })));
        assert!(savable(&json!({
            "confirmed": false,
            "same_subject": false,
            "independent_episodes": false,
            "extra_units": false,
            "real_improvement": false,
            "no_repeat": false,
            "replace_ok": false,
            "no_loss": false,
            "fact_direct": false,
            "fact_fit": false
        })));
        let mut missing = portrait(json!(true));
        missing.as_object_mut().unwrap().remove("fact_fit");
        assert!(!savable(&missing));
        let mut extra = portrait(json!(true));
        extra
            .as_object_mut()
            .unwrap()
            .insert("extra".to_string(), json!(true));
        assert!(!savable(&extra));
        let mut string_bool = portrait(json!(true));
        string_bool
            .as_object_mut()
            .unwrap()
            .insert("confirmed".to_string(), json!("true"));
        assert!(!savable(&string_bool));
        assert!(!savable(&json!({"confirmed": true, "same_subject": true})));
        assert!(!savable(&json!({
            "confirmed": true,
            "same_subject": true,
            "independent_episodes": true,
            "extra_units": true,
            "real_improvement": true,
            "no_repeat": true,
            "replace_ok": true,
            "no_loss": true,
            "fact_direct": true,
            "fact_fit": 1
        })));
    }

    #[test]
    fn caches_single_empty_facts_and_edits_through_open_and_complete() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let cache = open(path, "p1", "r1", &settings(1), false).unwrap();
        cache
            .complete("facts-prompt", json!({}), send(json!({"facts": []})))
            .unwrap();
        cache
            .complete("edits-prompt", json!({}), send(json!({"edits": []})))
            .unwrap();
        assert_eq!(cache.hits(), 0);
        drop(cache);

        let reopened = open(path, "p1", "r1", &settings(1), false).unwrap();
        let facts = reopened
            .complete(
                "facts-prompt",
                json!({}),
                send(json!({"error": "unexpected"})),
            )
            .unwrap();
        let edits = reopened
            .complete(
                "edits-prompt",
                json!({}),
                send(json!({"error": "unexpected"})),
            )
            .unwrap();
        assert_eq!(facts, json!({"facts": []}));
        assert_eq!(edits, json!({"edits": []}));
        assert_eq!(reopened.hits(), 2);
    }

    #[test]
    fn corrupt_row_is_dropped_and_reports_none() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let cache = open(path, "p", "r", &settings(1), false).unwrap();
        cache
            .complete("prompt", json!({}), send(object("ok")))
            .unwrap();
        {
            let db = cache.db.lock().unwrap();
            db.execute("UPDATE responses SET response = 'not json'", [])
                .unwrap();
        }
        assert!(cache
            .load(&cache.request_key("prompt", &json!({})))
            .is_none());
        drop(cache);
        let cache = open(path, "p", "r", &settings(1), false).unwrap();
        cache
            .complete("prompt", json!({}), send(object("fresh")))
            .unwrap();
        assert_eq!(cache.hits(), 0);
    }

    #[test]
    fn oversized_response_is_not_read() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let cache = open(path, "p", "r", &settings(1), false).unwrap();
        cache
            .complete("prompt", json!({}), send(object("ok")))
            .unwrap();
        let big = format!(
            "{{\"text\":\"{}\",\"units\":[1]}}",
            "x".repeat(MAX_RESPONSE_USIZE + 1)
        );
        {
            let db = cache.db.lock().unwrap();
            db.execute("UPDATE responses SET response = ?1", params![big])
                .unwrap();
        }
        assert!(cache
            .load(&cache.request_key("prompt", &json!({})))
            .is_none());
    }

    #[test]
    fn missing_directory_returns_none() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("nope");
        assert!(open(&missing, "p", "r", &settings(1), false).is_none());
    }
}
