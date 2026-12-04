use crate::settings::Result;
use rusqlite::{params, Connection, OpenFlags, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const NOTICE_VERSION: i64 = 1;
const MAX_EVENTS: i64 = 2000;
const RETENTION_MINUTES: i64 = 30 * 24 * 60;

#[derive(Clone, Copy, Debug, Default)]
pub struct Consent {
    pub accepted: bool,
    pub enabled: bool,
    pub events: usize,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Catalog,
    Timeline,
    Graph,
    Sources,
    Settings,
    Analysis,
    Writing,
    Maps,
    Guide,
}

impl Section {
    pub fn from_page(page: i32) -> Option<Self> {
        Some(match page {
            0 => Self::Catalog,
            1 => Self::Timeline,
            2 => Self::Graph,
            3 => Self::Sources,
            4 => Self::Settings,
            5 => Self::Analysis,
            6 => Self::Writing,
            7 => Self::Maps,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    OpenProject,
    SampleProject,
    SaveCard,
    OpenGraphCard,
    SaveGraph,
    ImportSource,
    ImportProject,
    ExportProject,
    NewWriting,
    SaveWriting,
    ExportWriting,
    ImportMap,
    ChangeMapMarker,
    SaveGeneratedMap,
    ApplyAnalysis,
    Analysis,
    EditorRevision,
    MapPrompt,
    MapImage,
    InstallEngine,
    DownloadWeights,
    AssessModel,
    TestModel,
    TestApi,
    TestWebDav,
    OnboardingCompleted,
    OnboardingSkipped,
}

impl Operation {
    pub fn from_callback(callback: &'static str) -> Option<Self> {
        Some(match callback {
            "on_open_project" => Self::OpenProject,
            "on_create_sample" => Self::SampleProject,
            "on_save_draft" => Self::SaveCard,
            "on_focus_graph_node" => Self::OpenGraphCard,
            "on_save_graph_display" => Self::SaveGraph,
            "on_import_source" => Self::ImportSource,
            "on_new_writing" => Self::NewWriting,
            "on_save_writing" => Self::SaveWriting,
            "on_export_writing" => Self::ExportWriting,
            "on_import_map" => Self::ImportMap,
            "on_place_map_pin" | "on_save_map_pin" | "on_delete_map_pin" => Self::ChangeMapMarker,
            "on_save_generated_map" => Self::SaveGeneratedMap,
            "on_apply_analysis" => Self::ApplyAnalysis,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ok,
    Error,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Event {
    SessionStarted {
        startup_ms: Option<u32>,
    },
    SessionEnded {
        result: Outcome,
    },
    RustPanic,
    SectionOpened {
        section: Section,
    },
    OperationFinished {
        operation: Operation,
        result: Outcome,
        duration_ms: u32,
    },
}

#[derive(Debug, Deserialize, Serialize)]
struct Entry {
    session_id: String,
    unix_time_minute: i64,
    app_version: String,
    platform: String,
    architecture: String,
    #[serde(flatten)]
    event: Event,
}

struct Session {
    id: String,
    generation: i64,
}

#[derive(Default)]
struct State {
    db: Option<Connection>,
    session: Option<Session>,
}

pub struct Diagnostics {
    path: PathBuf,
    state: Mutex<State>,
}

pub struct Measurement {
    session: String,
    operation: Operation,
    started: Instant,
}

#[derive(Clone, Copy)]
struct Policy {
    revision: i64,
    enabled: bool,
    generation: i64,
}

impl Policy {
    fn accepted(self) -> bool {
        self.revision == NOTICE_VERSION
    }
    fn recording(self) -> bool {
        self.accepted() && self.enabled
    }
}

fn minute() -> i64 {
    (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 60) as i64
}

fn duration_ms(duration: Duration) -> u32 {
    duration.as_millis().min(u32::MAX as u128) as u32
}

fn policy(db: &Connection) -> Result<Policy> {
    Ok(db.query_row(
        "SELECT revision,enabled,generation FROM consent WHERE id=1",
        [],
        |row| {
            Ok(Policy {
                revision: row.get(0)?,
                enabled: row.get(1)?,
                generation: row.get(2)?,
            })
        },
    )?)
}

fn prune(db: &Connection, now: i64) -> Result<()> {
    db.execute(
        "DELETE FROM entries WHERE minute < ?1",
        [now - RETENTION_MINUTES],
    )?;
    db.execute(
        "DELETE FROM entries WHERE seq < (SELECT seq FROM entries ORDER BY seq DESC LIMIT 1 OFFSET ?1)",
        [MAX_EVENTS - 1],
    )?;
    Ok(())
}

fn insert(tx: &Transaction<'_>, session: &Session, event: Event) -> Result<()> {
    let entry = Entry {
        session_id: session.id.clone(),
        unix_time_minute: minute(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        platform: std::env::consts::OS.into(),
        architecture: std::env::consts::ARCH.into(),
        event,
    };
    tx.execute(
        "INSERT INTO entries (minute, payload) VALUES (?1, ?2)",
        params![entry.unix_time_minute, serde_json::to_string(&entry)?],
    )?;
    prune(tx, entry.unix_time_minute)
}

impl Diagnostics {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            state: Mutex::new(State::default()),
        }
    }

    fn database<'a>(
        &self,
        state: &'a mut State,
        create: bool,
    ) -> Result<Option<&'a mut Connection>> {
        if state.db.is_none() {
            if !create && !self.path.is_file() {
                return Ok(None);
            }
            if create {
                fs::create_dir_all(self.path.parent().ok_or("Не найдена папка диагностики.")?)?;
            }
            let flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
            let db = Connection::open_with_flags(
                &self.path,
                if create {
                    flags | OpenFlags::SQLITE_OPEN_CREATE
                } else {
                    flags
                },
            )?;
            db.busy_timeout(Duration::from_millis(45))?;
            db.pragma_update(None, "secure_delete", true)?;
            if create {
                db.execute_batch(
                    "PRAGMA auto_vacuum=FULL;
                     BEGIN IMMEDIATE;
                     CREATE TABLE IF NOT EXISTS consent (
                         id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL,
                         enabled INTEGER NOT NULL, generation INTEGER NOT NULL);
                     CREATE TABLE IF NOT EXISTS entries (
                         seq INTEGER PRIMARY KEY, minute INTEGER NOT NULL, payload TEXT NOT NULL);
                     CREATE INDEX IF NOT EXISTS entries_minute ON entries(minute);
                     INSERT OR IGNORE INTO consent VALUES (1,0,0,0);
                     COMMIT;",
                )?;
            }
            state.db = Some(db);
        }
        Ok(state.db.as_mut())
    }

    pub fn initialize(&self, startup: Duration) -> Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Журнал диагностики недоступен.")?;
        if let Some(db) = self.database(&mut state, false)? {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let policy = policy(&tx)?;
            prune(&tx, minute())?;
            let session = self.start_session(&tx, policy, Some(startup))?;
            tx.commit()?;
            state.session = session;
        }
        Ok(())
    }

    fn start_session(
        &self,
        tx: &Transaction<'_>,
        policy: Policy,
        startup: Option<Duration>,
    ) -> Result<Option<Session>> {
        if !policy.recording() {
            return Ok(None);
        }
        let session = Session {
            id: Uuid::new_v4().to_string(),
            generation: policy.generation,
        };
        insert(
            tx,
            &session,
            Event::SessionStarted {
                startup_ms: startup.map(duration_ms),
            },
        )?;
        Ok(Some(session))
    }

    pub fn set_consent(&self, accepted: bool) -> Result<()> {
        self.configure(Some(accepted), None)
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<()> {
        self.configure(None, Some(enabled))
    }

    fn configure(&self, consent: Option<bool>, enabled: Option<bool>) -> Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Журнал диагностики недоступен.")?;
        let Some(db) = self.database(&mut state, consent == Some(true))? else {
            return if enabled == Some(true) {
                Err("Сначала отметьте согласие на сбор и предоставление отчёта.".into())
            } else {
                Ok(())
            };
        };
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous = policy(&tx)?;
        let accepted = consent.unwrap_or(previous.accepted());
        if enabled == Some(true) && !accepted {
            return Err("Сначала отметьте согласие на сбор и предоставление отчёта.".into());
        }
        let active = accepted && enabled.unwrap_or(previous.recording());
        let revision = if accepted { NOTICE_VERSION } else { 0 };
        if previous.revision == revision && previous.enabled == active {
            return Ok(());
        }
        let generation = previous.generation + 1;
        tx.execute(
            "UPDATE consent SET revision=?1,enabled=?2,generation=?3 WHERE id=1",
            params![revision, active, generation],
        )?;
        let session = self.start_session(
            &tx,
            Policy {
                revision,
                enabled: active,
                generation,
            },
            None,
        )?;
        tx.commit()?;
        state.session = session;
        Ok(())
    }

    pub fn status(&self) -> Result<Consent> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Журнал диагностики недоступен.")?;
        let Some(db) = self.database(&mut state, false)? else {
            return Ok(Consent::default());
        };
        let policy = policy(db)?;
        let events = db.query_row(
            "SELECT count(*) FROM entries WHERE minute>=?1",
            [minute() - RETENTION_MINUTES],
            |row| row.get::<_, i64>(0),
        )?;
        Ok(Consent {
            accepted: policy.accepted(),
            enabled: policy.recording(),
            events: usize::try_from(events)?,
        })
    }

    pub fn begin(&self, operation: Operation) -> Option<Measurement> {
        let state = self.state.try_lock().ok()?;
        let session = state.session.as_ref()?.id.clone();
        Some(Measurement {
            session,
            operation,
            started: Instant::now(),
        })
    }

    pub fn complete(&self, measurement: Option<Measurement>, result: Outcome) {
        if let Some(measurement) = measurement {
            self.record(
                Event::OperationFinished {
                    operation: measurement.operation,
                    result,
                    duration_ms: duration_ms(measurement.started.elapsed()),
                },
                Some(&measurement.session),
            );
        }
    }

    pub fn section(&self, section: Section) {
        self.record(Event::SectionOpened { section }, None);
    }
    pub fn panic(&self) {
        self.record(Event::RustPanic, None);
    }
    pub fn finish(&self, result: Outcome) {
        self.record(Event::SessionEnded { result }, None);
    }

    fn record(&self, event: Event, expected_session: Option<&str>) {
        let Ok(mut state) = self.state.try_lock() else {
            return;
        };
        let State {
            db: Some(db),
            session: Some(session),
        } = &mut *state
        else {
            return;
        };
        if expected_session.is_some_and(|id| id != session.id) {
            return;
        }
        let _ = (|| -> Result<()> {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let active = policy(&tx)?;
            if active.recording() && active.generation == session.generation {
                insert(&tx, session, event)?;
                tx.commit()?;
            }
            Ok(())
        })();
    }

    fn entries(&self, require_consent: bool, limit: i64) -> Result<Vec<Entry>> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Журнал диагностики недоступен.")?;
        let Some(db) = self.database(&mut state, false)? else {
            return Ok(Vec::new());
        };
        let tx = db.transaction()?;
        if require_consent && !policy(&tx)?.accepted() {
            return Err("Для экспорта отчёта необходимо согласие.".into());
        }
        let mut query =
            tx.prepare("SELECT payload FROM entries WHERE minute>=?1 ORDER BY seq DESC LIMIT ?2")?;
        let rows = query.query_map(params![minute() - RETENTION_MINUTES, limit], |row| {
            row.get::<_, String>(0)
        })?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(serde_json::from_str::<Entry>(&row?)?);
        }
        entries.reverse();
        Ok(entries)
    }

    pub fn preview(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(&self.entries(false, 30)?)?)
    }

    pub fn export(&self, destination: &Path) -> Result<()> {
        if destination
            .extension()
            .and_then(|value| value.to_str())
            .is_none_or(|value| !value.eq_ignore_ascii_case("json"))
        {
            return Err("Для отчёта используйте расширение .json.".into());
        }
        let entries = self.entries(true, MAX_EVENTS)?;
        if entries.is_empty() {
            return Err("В журнале пока нет записей.".into());
        }
        let parent = destination.parent().ok_or("Выберите папку для отчёта.")?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(
            &mut file,
            &serde_json::json!({ "format_version": 1, "events": entries }),
        )?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(destination)?;
        Ok(())
    }

    pub fn clear(&self) -> Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Журнал диагностики недоступен.")?;
        if let Some(db) = self.database(&mut state, false)? {
            db.execute("DELETE FROM entries", [])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_opt_in_and_invalidates_measurements_after_revocation() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("diagnostics.sqlite3");
        let log = Diagnostics::new(path.clone());
        log.initialize(Duration::from_millis(40))?;
        log.panic();
        assert!(log.begin(Operation::Analysis).is_none());
        assert!(log.set_enabled(true).is_err());
        assert!(!path.exists());

        log.set_consent(true)?;
        assert_eq!(log.status()?.events, 0);
        log.set_enabled(true)?;
        log.section(Section::Graph);
        let task = log.begin(Operation::MapImage);
        log.complete(task, Outcome::Ok);
        let another = Diagnostics::new(path);
        another.initialize(Duration::from_millis(100))?;
        let pending = another.begin(Operation::Analysis);
        let count = log.status()?.events;
        log.set_consent(false)?;
        another.complete(pending, Outcome::Error);
        another.panic();
        assert_eq!(another.status()?.events, count);
        let report = temp.path().join("report.json");
        assert!(log.export(&report).is_err());
        assert!(!report.exists());
        assert!(log.preview()?.contains("map_image"));

        log.set_consent(true)?;
        log.set_enabled(true)?;
        log.export(&report)?;
        let data: serde_json::Value = serde_json::from_slice(&fs::read(report)?)?;
        assert_eq!(data["format_version"], 1);
        assert!(data["events"].as_array().unwrap().iter().any(|entry| {
            entry["operation"] == "map_image"
                && entry["result"] == "ok"
                && entry["duration_ms"].is_u64()
        }));
        assert!(!data.to_string().contains("rust_panic"));
        log.panic();
        log.finish(Outcome::Ok);
        assert!(log.preview()?.contains("rust_panic"));
        assert!(log.preview()?.contains("session_ended"));
        log.clear()?;
        assert_eq!(log.status()?.events, 0);
        Ok(())
    }

    #[test]
    fn keeps_only_recent_entries_and_limits_the_preview() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let log = Diagnostics::new(temp.path().join("test.sqlite3"));
        log.set_consent(true)?;
        log.set_enabled(true)?;
        {
            let mut state = log.state.lock().unwrap();
            let db = state.db.as_mut().unwrap();
            let tx = db.transaction()?;
            let now = minute();
            let payload: String =
                tx.query_row("SELECT payload FROM entries LIMIT 1", [], |row| row.get(0))?;
            tx.execute(
                "INSERT INTO entries (minute,payload) VALUES (?1,?2)",
                params![now - RETENTION_MINUTES - 1, payload],
            )?;
            for _ in 0..MAX_EVENTS {
                tx.execute(
                    "INSERT INTO entries (minute,payload) VALUES (?1,?2)",
                    params![now, payload],
                )?;
            }
            prune(&tx, now)?;
            let count: i64 = tx.query_row("SELECT count(*) FROM entries", [], |row| row.get(0))?;
            assert_eq!(count, MAX_EVENTS);
            tx.commit()?;
        }
        let preview: serde_json::Value = serde_json::from_str(&log.preview()?)?;
        assert_eq!(preview.as_array().unwrap().len(), 30);
        Ok(())
    }
}
