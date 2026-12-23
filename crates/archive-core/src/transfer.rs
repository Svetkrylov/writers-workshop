use crate::{
    model::{CustomRecordType, Kind, Project, Record, Relation, Subcategory, World},
    storage::{
        catalog_key, invalid, open_at_version, project, read_world, register_tag, reindex_record,
        Archive, Result, SCHEMA_VERSION,
    },
};
use rusqlite::{
    backup::{Backup, StepResult},
    limits::Limit,
    params, params_from_iter,
    types::{ToSqlOutput, ValueRef},
    Connection, OpenFlags, ToSql, Transaction,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    thread,
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
use uuid::Uuid;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

const FORMAT: &str = "writer-workshop-project";
const VERSION: u32 = 1;
const DATABASE: &str = "project.sqlite3";
const MANIFEST: &str = "manifest.json";
const MAX_DATABASE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_JSON_BYTES: u64 = 256 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ROW_BYTES: i32 = 64 * 1024 * 1024;

const TABLES: [(&str, u32); 18] = [
    ("project", 1),
    ("sources", 1),
    ("custom_record_types", 4),
    ("subcategories", 2),
    ("project_tags", 2),
    ("records", 1),
    ("relations", 1),
    ("revisions", 1),
    ("record_facts", 5),
    ("writing_documents", 6),
    ("world_maps", 7),
    ("map_markers", 7),
    ("record_images", 8),
    ("analysis_drafts", 10),
    ("world_periods", 11),
    ("comic_pages", 11),
    ("world_reviews", 11),
    ("wiki_articles", 12),
];

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    format: String,
    version: u32,
    schema_version: u32,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    project_view: Value,
}

pub struct ImportedProject {
    pub project: Project,
    pub project_view: Value,
    pub missing_sources: usize,
    pub detached_dates: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyExport {
    format: String,
    version: u32,
    project: Project,
    records: Vec<Record>,
    #[serde(default)]
    relations: Vec<Relation>,
    #[serde(default)]
    sources: Vec<LegacySource>,
    #[serde(default)]
    subcategories: Vec<Subcategory>,
    #[serde(default)]
    custom_record_types: Vec<CustomRecordType>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacySource {
    id: String,
    title: String,
    paragraph_count: u32,
    body: Option<String>,
}

impl Archive {
    pub fn export_package(&self, id: &str, path: &Path, project_view: Value) -> Result<()> {
        let parent = path
            .parent()
            .filter(|path| path.is_dir())
            .ok_or_else(|| invalid("Папка экспорта недоступна."))?;
        if path.try_exists()? {
            return Err(invalid("Такой файл уже существует. Укажите другое имя."));
        }
        let mut output = NamedTempFile::new_in(parent)?;
        let snapshot = NamedTempFile::new_in(parent)?;
        let mut source = self.connection(id)?;
        let read = source.transaction()?;
        // Establish a WAL read snapshot before using the incremental Backup API.
        project(&read)?;
        let mut target = Connection::open(snapshot.path())?;
        backup(&read, &mut target)?;
        read.commit()?;
        target.pragma_update(None, "journal_mode", "DELETE")?;
        drop(target);
        if snapshot.as_file().metadata()?.len() > MAX_DATABASE_BYTES {
            return Err(invalid(
                "Снимок проекта превышает допустимый размер архива.",
            ));
        }

        let mut zip = ZipWriter::new(output.as_file_mut());
        let manifest = serde_json::to_vec(&Manifest {
            format: FORMAT.into(),
            version: VERSION,
            schema_version: SCHEMA_VERSION,
            project_view,
        })?;
        if manifest.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(invalid(
                "Настройки проекта превышают допустимый размер архива.",
            ));
        }
        zip.start_file(MANIFEST, SimpleFileOptions::default())?;
        zip.write_all(&manifest)?;
        zip.start_file(
            DATABASE,
            SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .large_file(true),
        )?;
        io::copy(&mut BufReader::new(snapshot.reopen()?), &mut zip)?;
        zip.finish()?.sync_all()?;
        persist(output, path)
    }

    pub fn import_project(&self, path: &Path) -> Result<ImportedProject> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut input = BufReader::new(file);
        let prefix = input.fill_buf()?;
        let workspace = tempfile::tempdir_in(&self.root)?;
        let staging = NamedTempFile::new_in(workspace.path())?;
        let (project_view, detached_dates) = if prefix.starts_with(b"PK\x03\x04") {
            let mut payload = NamedTempFile::new_in(workspace.path())?;
            let manifest = unpack(input, payload.as_file_mut())?;
            copy_database(
                payload.path(),
                staging.path(),
                Some(manifest.schema_version),
            )?;
            (manifest.project_view, 0)
        } else if prefix.starts_with(b"SQLite format 3\0") {
            if size > MAX_DATABASE_BYTES {
                return Err(invalid("Файл базы проекта превышает допустимый размер."));
            }
            copy_database(path, staging.path(), None)?;
            (Value::Null, 0)
        } else {
            if prefix.starts_with(&[0xEF, 0xBB, 0xBF]) {
                input.consume(3);
            }
            if !input
                .fill_buf()?
                .iter()
                .copied()
                .find(|byte| !byte.is_ascii_whitespace())
                .is_some_and(|byte| byte == b'{')
            {
                return Err(invalid(
                    "Выберите архив .writerproj, базу SQLite или экспорт проекта JSON.",
                ));
            }
            if size > MAX_JSON_BYTES {
                return Err(invalid("Экспорт JSON превышает допустимый размер. Для больших проектов используйте архив .writerproj."));
            }
            let export = serde_json::from_reader(input.take(MAX_JSON_BYTES))?;
            (Value::Null, copy_legacy(export, staging.path())?)
        };
        let id = Uuid::new_v4().to_string();
        let mut db = open_at_version(staging.path(), false, SCHEMA_VERSION)?;
        let tx = db.transaction()?;
        if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
            return Err(invalid("В проекте есть ссылки на отсутствующие записи."));
        }
        let world = read_world(&tx)?;
        validate_references(&world)?;
        let name = self.unique_import_name(&world.project.name)?;
        let changed = tx.execute("UPDATE project SET id=?1,name=?2", params![id, name])?;
        if changed != 1 {
            return Err(invalid("В файле должен находиться ровно один проект."));
        }
        for record in &world.records {
            reindex_record(&tx, record)?;
        }
        let missing_sources: u32 = tx.query_row(
            "SELECT count(*) FROM sources WHERE body='' AND paragraph_count>0",
            [],
            |row| row.get(0),
        )?;
        tx.commit()?;
        let integrity: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
        if integrity != "ok" {
            return Err(invalid("Проверка целостности базы проекта не пройдена."));
        }
        db.pragma_update(None, "journal_mode", "DELETE")?;
        drop(db);
        staging.as_file().sync_all()?;
        persist(staging, &self.path(&id)?)?;
        Ok(ImportedProject {
            project: Project {
                id,
                name,
                ..world.project
            },
            project_view,
            missing_sources: missing_sources as usize,
            detached_dates,
        })
    }

    fn unique_import_name(&self, name: &str) -> Result<String> {
        if name.trim().is_empty() {
            return Err(invalid("В файле отсутствует название проекта."));
        }
        let taken: HashSet<_> = self
            .projects()?
            .into_iter()
            .map(|entry| catalog_key(&entry.name))
            .collect();
        let name: String = name.trim().chars().take(120).collect();
        if !taken.contains(&catalog_key(&name)) {
            return Ok(name);
        }
        let prefix: String = name.chars().take(106).collect();
        Ok((2..)
            .map(|number| format!("{prefix} ({number})"))
            .find(|candidate| !taken.contains(&catalog_key(candidate)))
            .expect("there are finitely many project names"))
    }
}

fn persist(staging: NamedTempFile, path: &Path) -> Result<()> {
    staging.persist_noclobber(path).map_err(|error| {
        if error.error.kind() == io::ErrorKind::AlreadyExists {
            invalid("Такой файл уже существует. Укажите другое имя.")
        } else {
            error.error.into()
        }
    })?;
    Ok(())
}

fn backup(source: &Connection, target: &mut Connection) -> Result<()> {
    let task = Backup::new(source, target)?;
    let mut last_progress = Instant::now();
    loop {
        match task.step(1024)? {
            StepResult::Done => return Ok(()),
            StepResult::More => last_progress = Instant::now(),
            _ if last_progress.elapsed() < Duration::from_secs(8) => {
                thread::sleep(Duration::from_millis(40))
            }
            _ => {
                return Err(invalid(
                    "Проект занят. Повторите экспорт после завершения записи.",
                ))
            }
        }
    }
}

fn unpack(input: BufReader<File>, destination: &mut File) -> Result<Manifest> {
    let mut zip = ZipArchive::new(input)?;
    if zip.len() != 2 {
        return Err(invalid(
            "Архив проекта должен содержать один манифест и одну базу.",
        ));
    }
    let manifest: Manifest = {
        let mut entry = zip.by_name(MANIFEST)?;
        if entry.size() > MAX_MANIFEST_BYTES {
            return Err(invalid("Манифест проекта слишком большой."));
        }
        let mut bytes = Vec::new();
        entry
            .by_ref()
            .take(MAX_MANIFEST_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 != entry.size() || bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(invalid("Манифест проекта повреждён."));
        }
        serde_json::from_slice(&bytes)?
    };
    if manifest.format != FORMAT || manifest.version != VERSION {
        return Err(invalid(
            "Этот формат или версия архива проекта не поддерживается.",
        ));
    }
    if !(1..=SCHEMA_VERSION).contains(&manifest.schema_version) {
        return Err(invalid("Эта версия базы проекта пока не поддерживается."));
    }
    let mut entry = zip.by_name(DATABASE)?;
    let size = entry.size();
    if size == 0 || size > MAX_DATABASE_BYTES {
        return Err(invalid("Размер базы в архиве проекта недопустим."));
    }
    let copied = io::copy(
        &mut entry.by_ref().take(MAX_DATABASE_BYTES + 1),
        destination,
    )?;
    if copied != size || copied > MAX_DATABASE_BYTES {
        return Err(invalid("База в архиве проекта повреждена."));
    }
    destination.flush()?;
    Ok(manifest)
}

fn copy_database(source: &Path, destination: &Path, expected_version: Option<u32>) -> Result<()> {
    let mut input = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    input.busy_timeout(Duration::from_secs(5))?;
    input.pragma_update(None, "trusted_schema", false)?;
    input.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_ROW_BYTES)?;
    let read = input.transaction()?;
    let version: u32 = read.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if !(1..=SCHEMA_VERSION).contains(&version) {
        return Err(invalid("Эта версия базы проекта пока не поддерживается."));
    }
    if expected_version.is_some_and(|expected| expected != version) {
        return Err(invalid("Версия базы не совпадает с манифестом архива."));
    }
    let mut output = open_at_version(destination, true, version)?;
    let write = output.transaction()?;
    write.pragma_update(None, "defer_foreign_keys", true)?;
    for (table, first) in TABLES {
        if first <= version && (table != "record_images" || version == 8) {
            copy_table(&read, &write, table)?;
        }
    }
    if version >= 9 {
        copy_table(&read, &write, "record_gallery")?;
    }
    write.commit()?;
    read.commit()?;
    Ok(())
}

fn copy_table(source: &Transaction<'_>, target: &Transaction<'_>, table: &str) -> Result<()> {
    struct Borrowed<'a>(ValueRef<'a>);

    impl ToSql for Borrowed<'_> {
        fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
            Ok(ToSqlOutput::Borrowed(self.0))
        }
    }

    let ordinary: bool = source.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main' AND name=?1 AND type='table')",
        [table], |row| row.get(0),
    )?;
    if !ordinary {
        return Err(invalid("В базе отсутствует обязательная таблица проекта."));
    }
    let mut schema = target.prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid")?;
    let names = schema
        .query_map([table], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let fields = names
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(",");
    let select = names
        .iter()
        .map(|name| format!("t.\"{name}\""))
        .collect::<Vec<_>>()
        .join(",");
    let parameters = vec!["?"; names.len()].join(",");
    let mut from = source.prepare(&format!(
        "SELECT {select} FROM main.\"{table}\" AS t ORDER BY t.rowid"
    ))?;
    let mut rows = from.query([])?;
    let mut into = target.prepare(&format!(
        "INSERT INTO \"{table}\" ({fields}) VALUES ({parameters})"
    ))?;
    while let Some(row) = rows.next()? {
        let values = (0..names.len())
            .map(|index| row.get_ref(index).map(Borrowed))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        into.execute(params_from_iter(values))?;
    }
    Ok(())
}

fn copy_legacy(mut export: LegacyExport, path: &Path) -> Result<usize> {
    if export.format != "writer-archive-export" || export.version != 1 {
        return Err(invalid(
            "Этот формат или версия экспорта JSON не поддерживается.",
        ));
    }
    let mut db = open_at_version(path, true, SCHEMA_VERSION)?;
    let tx = db.transaction()?;
    let item = export.project;
    tx.execute(
        "INSERT INTO project VALUES (?1,?2,?3,?4)",
        params![item.id, item.name, item.description, item.sample],
    )?;
    for source in export.sources {
        let body = source.body.unwrap_or_default();
        if !body.is_empty()
            && body.lines().filter(|line| !line.trim().is_empty()).count()
                != source.paragraph_count as usize
        {
            return Err(invalid("Число абзацев не совпадает с текстом источника."));
        }
        tx.execute(
            "INSERT INTO sources VALUES (?1,?2,?3,?4)",
            params![source.id, source.title, body, source.paragraph_count],
        )?;
    }
    for kind in export.custom_record_types {
        tx.execute(
            "INSERT INTO custom_record_types VALUES (?1,?2,?3,?4)",
            params![
                kind.id,
                kind.name,
                catalog_key(&kind.name),
                kind.base_kind.as_str()
            ],
        )?;
    }
    for category in export.subcategories {
        tx.execute("INSERT INTO subcategories (id,kind,name,name_key,custom_type_id) VALUES (?1,?2,?3,?4,?5)",
            params![category.id, category.kind.as_str(), category.name, catalog_key(&category.name), category.custom_type_id])?;
    }
    for tag in export.tags {
        register_tag(&tx, &tag)?;
    }
    // Older exports could omit archived events while leaving references to them.
    let known: HashSet<_> = export
        .records
        .iter()
        .map(|record| record.id.clone())
        .collect();
    let mut detached = 0;
    for entry in &mut export.records {
        if entry
            .timing
            .anchor_id
            .as_ref()
            .is_some_and(|id| !known.contains(id))
        {
            entry.timing.anchor_id = None;
            entry.timing.order = None;
            detached += 1;
        }
        for tag in &mut entry.tags {
            *tag = register_tag(&tx, tag)?;
        }
        tx.execute(
            "INSERT INTO records (id,kind,title,summary,aliases,tags,properties,timing,source_id,source_paragraph,archived,updated_at,subcategory_id,custom_type_id)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![entry.id, entry.kind.as_str(), entry.title, entry.summary,
                serde_json::to_string(&entry.aliases)?, serde_json::to_string(&entry.tags)?,
                serde_json::to_string(&entry.properties)?, serde_json::to_string(&entry.timing)?,
                entry.source_id, entry.source_paragraph, entry.archived, entry.updated_at,
                entry.subcategory_id, entry.custom_type_id],
        )?;
        for fact in &entry.facts {
            tx.execute(
                "INSERT INTO record_facts (record_id,source_id,data) VALUES (?1,?2,?3)",
                params![
                    entry.id,
                    fact.source_id,
                    serde_json::to_string(&fact.claim)?
                ],
            )?;
        }
    }
    for mut edge in export.relations {
        if edge
            .start_event_id
            .as_ref()
            .is_some_and(|id| !known.contains(id))
        {
            edge.start_event_id = None;
            detached += 1;
        }
        if edge
            .end_event_id
            .as_ref()
            .is_some_and(|id| !known.contains(id))
        {
            edge.end_event_id = None;
            edge.end_unknown = true;
            detached += 1;
        }
        let source = edge.evidence.as_ref().map(|proof| proof.source_id.as_str());
        let paragraph = edge.evidence.as_ref().map(|proof| proof.paragraph);
        tx.execute(
            "INSERT INTO relations (id,source_id,target_id,label,directed,start_event_id,end_event_id,end_unknown,evidence_source_id,evidence_paragraph)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![edge.id, edge.source_id, edge.target_id, edge.label, edge.directed,
                edge.start_event_id, edge.end_event_id, edge.end_unknown, source, paragraph],
        )?;
    }
    tx.commit()?;
    Ok(detached)
}

fn validate_references(world: &World) -> Result<()> {
    let events: HashSet<_> = world
        .records
        .iter()
        .filter(|record| record.kind == Kind::Event)
        .map(|record| record.id.as_str())
        .collect();
    let sources: HashMap<_, _> = world
        .sources
        .iter()
        .map(|source| (source.id.as_str(), source.paragraph_count))
        .collect();
    let checks_paragraph = |source: &str, paragraph| {
        sources
            .get(source)
            .is_some_and(|last| (1..=*last).contains(&paragraph))
    };
    let checks_event = |id: Option<&str>| id.is_none_or(|id| events.contains(id));
    for record in &world.records {
        if !checks_event(record.timing.anchor_id.as_deref()) {
            return Err(invalid(
                "В проекте есть ссылка на отсутствующее опорное событие.",
            ));
        }
        if record.source_paragraph.is_some_and(|paragraph| {
            !record
                .source_id
                .as_deref()
                .is_some_and(|id| checks_paragraph(id, paragraph))
        }) || record.facts.iter().any(|fact| {
            fact.claim
                .evidence
                .iter()
                .any(|proof| !checks_paragraph(&fact.source_id, proof.paragraph))
        }) {
            return Err(invalid(
                "В проекте есть ссылка на отсутствующий абзац источника.",
            ));
        }
    }
    for edge in &world.relations {
        if !checks_event(edge.start_event_id.as_deref())
            || !checks_event(edge.end_event_id.as_deref())
        {
            return Err(invalid("Граница связи ссылается на отсутствующее событие."));
        }
        if edge
            .evidence
            .as_ref()
            .is_some_and(|proof| !checks_paragraph(&proof.source_id, proof.paragraph))
        {
            return Err(invalid(
                "Доказательство связи ссылается на отсутствующий абзац.",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn exports_committed_wal_changes_and_imports_independent_copies() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let origin = Archive::new(directory.path().join("Автор"))?;
        let destination = Archive::new(directory.path().join("Открыть на другом ПК"))?;
        let project = origin.create_sample(str::to_owned)?;
        let db_path = origin.path(&project.id)?;
        let wiki_id = origin.world(&project.id)?.records.first().ok_or_else(|| invalid("missing fixture record"))?.id.clone();
        let expected_wiki = serde_json::json!({"proposal":{"record_id":wiki_id,"title":"Северная корона","sections":[]},"citations":[]});
        origin.update_wiki_article(&project.id, &wiki_id, |_| Ok(expected_wiki.clone()))?;
        let write = origin.connection(&project.id)?;
        write.execute("UPDATE project SET description = 'Запись в WAL'", [])?;
        write.execute(
            "INSERT INTO record_gallery(record_id,image,thumbnail,preview)
             VALUES((SELECT id FROM records ORDER BY id LIMIT 1),x'0102',x'0304',x'0506')",
            [],
        )?;
        let path = directory.path().join("Северная корона.writerproj");
        let view = serde_json::json!({"timeline": {"start": "example"}});
        origin.export_package(&project.id, &path, view.clone())?;
        let original_file = fs::read(&path)?;
        assert!(origin
            .export_package(&project.id, &path, Value::Null)
            .is_err());
        assert_eq!(fs::read(path.as_path())?, original_file);

        let imported = destination.import_project(&path)?;
        let again = destination.import_project(&path)?;
        let from_sqlite = destination.import_project(&db_path)?;
        assert_ne!(imported.project.id, project.id);
        assert_ne!(again.project.id, imported.project.id);
        assert_eq!(imported.project.name, project.name);
        assert_eq!(again.project.name, format!("{} (2)", project.name));
        assert_eq!(from_sqlite.project.description, "Запись в WAL");
        assert_eq!(imported.project.description, "Запись в WAL");
        assert_eq!(imported.project_view, view);
        let thumbnails = destination.record_thumbnails(&imported.project.id, None)?;
        assert_eq!(thumbnails.len(), 1);
        let thumbnail = &thumbnails[0];
        assert_eq!(thumbnail.bytes, [3, 4]);
        assert_eq!(
            destination.record_image(
                &imported.project.id,
                &thumbnail.record_id,
                thumbnail.image_id
            )?,
            Some(vec![1, 2])
        );
        assert_eq!(
            destination.record_previews(&imported.project.id, &thumbnail.record_id)?,
            vec![(thumbnail.image_id, vec![5, 6])]
        );
        let world = origin.world(&project.id)?;
        let copy = destination.world(&imported.project.id)?;
        assert_eq!(
            serde_json::to_value(world.records)?,
            serde_json::to_value(&copy.records)?
        );
        assert_eq!(
            serde_json::to_value(world.relations)?,
            serde_json::to_value(&copy.relations)?
        );
        assert_eq!(destination.wiki_article(&imported.project.id, &wiki_id)?, Some(expected_wiki.clone()));
        assert_eq!(destination.wiki_article(&again.project.id, &wiki_id)?, Some(expected_wiki));
        let record = &copy.records[0];
        assert!(destination
            .search(&imported.project.id, &record.title)?
            .contains(&record.id));
        destination.set_archived(&imported.project.id, &record.id, true)?;
        assert!(destination
            .world(&again.project.id)?
            .records
            .iter()
            .any(|item| item.id == record.id && !item.archived));

        let broken = directory.path().join("broken.writerproj");
        fs::write(&broken, &original_file[..original_file.len() / 2])?;
        assert!(destination.import_project(&broken).is_err());
        assert_eq!(destination.projects()?.len(), 3);
        assert_eq!(fs::read_dir(&destination.root)?.count(), 3);
        Ok(())
    }

    #[test]
    fn migrates_version_one_without_copying_unrecognized_tables() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("old.sqlite3");
        let db = open_at_version(&path, true, 1)?;
        db.execute_batch(
            "INSERT INTO project VALUES ('old','Early project','',0);
             CREATE TABLE unrelated_data (key TEXT);
             INSERT INTO unrelated_data VALUES ('exclude');",
        )?;
        drop(db);
        let archive = Archive::new(directory.path().join("projects"))?;
        let imported = archive.import_project(&path)?;
        let copy = archive.connection(&imported.project.id)?;
        let version: u32 = copy.pragma_query_value(None, "user_version", |row| row.get(0))?;
        assert_eq!(version, SCHEMA_VERSION);
        assert!(!copy
            .prepare("SELECT 1 FROM sqlite_schema WHERE name='unrelated_data'")?
            .exists([])?);
        assert_eq!(imported.project.name, "Early project");
        Ok(())
    }
}
