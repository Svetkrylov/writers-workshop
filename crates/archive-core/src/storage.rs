use crate::analysis::{AppliedAnalysis, ClaimStatus, Excerpt, ReviewedAnalysis};
use crate::model::*;
use rusqlite::{params, Connection, OptionalExtension, Params, Row, Transaction};
use serde::{de::DeserializeOwned, Serialize, Serializer};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

mod maintenance;
pub use maintenance::AppliedMaintenance;

const SELECT_RECORDS: &str = "SELECT id,kind,title,summary,aliases,tags,properties,timing,source_id,source_paragraph,archived,updated_at,subcategory_id,custom_type_id,
 (SELECT json_group_array(json_set(data,'$.sourceId',source_id))
  FROM (SELECT data,source_id FROM record_facts WHERE record_id=records.id ORDER BY id))
 FROM records";
const SELECT_RELATIONS: &str = "SELECT id,source_id,target_id,label,directed,start_event_id,end_event_id,end_unknown,evidence_source_id,evidence_paragraph FROM relations";
pub(crate) const SCHEMA_VERSION: u32 = 12;
pub const MAX_RECORD_IMAGE_BYTES: usize = 24 * 1024 * 1024;
const MAX_WIKI_ARTICLE_BYTES: usize = 8 * 1024 * 1024;

pub struct CardImage {
    pub image: Vec<u8>,
    pub thumbnail: Vec<u8>,
    pub preview: Vec<u8>,
}

#[derive(Default)]
pub struct RecordImageEdit<'a> {
    pub remove: &'a [i64],
    pub add: &'a [CardImage],
}

pub struct RecordThumbnail {
    pub record_id: String,
    pub image_id: i64,
    pub bytes: Vec<u8>,
}
pub(crate) const MAX_SOURCE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Input(String),
    #[error("Ошибка локальной базы: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("Ошибка доступа к файлам: {0}")]
    Io(#[from] std::io::Error),
    #[error("Ошибка данных: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Ошибка архива проекта: {0}")]
    Zip(#[from] zip::result::ZipError),
}

impl Serialize for Error {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn invalid(message: &str) -> Error {
    Error::Input(message.into())
}

#[derive(Clone)]
pub struct Archive {
    pub(crate) root: PathBuf,
}

impl Archive {
    pub fn new(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    pub fn projects(&self) -> Result<Vec<Project>> {
        let mut projects = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let path = entry?.path();
            if path.extension().and_then(|value| value.to_str()) != Some("sqlite3") {
                continue;
            }
            if path
                .file_stem()
                .and_then(|name| name.to_str())
                .and_then(|name| Uuid::parse_str(name).ok())
                .is_some()
            {
                let db =
                    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                db.busy_timeout(Duration::from_secs(3))?;
                let version: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
                if !(1..=SCHEMA_VERSION).contains(&version) {
                    return Err(invalid("Эта версия базы проекта пока не поддерживается."));
                }
                projects.push(project(&db)?);
            }
        }
        projects.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(projects)
    }

    pub fn create(&self, name: String, description: String, sample: bool) -> Result<Project> {
        self.create_project(name, description, sample, str::to_owned)
    }

    pub fn create_sample(&self, translate: impl Fn(&str) -> String) -> Result<Project> {
        self.create_project(String::new(), String::new(), true, translate)
    }

    fn create_project(
        &self,
        name: String,
        description: String,
        sample: bool,
        translate: impl Fn(&str) -> String,
    ) -> Result<Project> {
        let id = Uuid::new_v4().to_string();
        let (name, description): (String, String) = if sample {
            (
                translate("Северная корона"),
                translate("Мир о городе на границе вечной зимы."),
            )
        } else {
            (
                required(name, 120, "Введите название проекта")?,
                description.trim().into(),
            )
        };
        if description.chars().count() > 4000 {
            return Err(invalid("Описание проекта слишком длинное."));
        }
        let value = Project {
            id,
            name,
            description,
            sample,
        };
        let path = self.path(&value.id)?;
        let staging = path.with_extension("creating");
        let mut db = open(&staging, true)?;
        let tx = db.transaction()?;
        tx.execute(
            "INSERT INTO project VALUES (?1,?2,?3,?4)",
            params![value.id, value.name, value.description, value.sample],
        )?;
        if sample {
            seed(&tx, &translate)?;
        }
        tx.commit()?;
        drop(db);
        fs::rename(staging, path)?;
        Ok(value)
    }

    pub(crate) fn path(&self, id: &str) -> Result<PathBuf> {
        let id = Uuid::parse_str(id).map_err(|_| invalid("Неверный идентификатор проекта."))?;
        Ok(self.root.join(format!("{id}.sqlite3")))
    }

    pub(crate) fn connection(&self, id: &str) -> Result<Connection> {
        let path = self.path(id)?;
        if !path.is_file() {
            return Err(invalid("Проект не найден."));
        }
        open(&path, false)
    }

    pub fn remove_project(&self, id: &str) -> Result<PathBuf> {
        let path = self.path(id)?;
        if !fs::symlink_metadata(&path)?.file_type().is_file() {
            return Err(invalid("Проект не найден."));
        }
        let root = self.root.canonicalize()?;
        let deleted = root.join(".deleted-projects");
        fs::create_dir_all(&deleted)?;
        let deleted = deleted.canonicalize()?;
        if deleted.parent() != Some(root.as_path()) {
            return Err(invalid(
                "Папка удалённых проектов должна находиться внутри хранилища.",
            ));
        }
        // SQLite finishes the WAL before switching journal mode. Moving just the
        // database is safe once SQLite has verified that no other writer holds it.
        let db = self.connection(id)?;
        let mode: String = db.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))?;
        if !mode.eq_ignore_ascii_case("delete") {
            return Err(invalid(
                "Закройте проект в других окнах и повторите удаление.",
            ));
        }
        db.close().map_err(|(_, error)| error)?;
        let slot = tempfile::Builder::new()
            .prefix("project-")
            .tempdir_in(deleted)?;
        let target = slot.path().join(path.file_name().unwrap());
        fs::rename(&path, &target)?;
        let _ = slot.keep();
        Ok(target)
    }

    pub fn world(&self, id: &str) -> Result<World> {
        let mut db = self.connection(id)?;
        let tx = db.transaction()?;
        let world = read_world(&tx)?;
        tx.commit()?;
        Ok(world)
    }

    pub fn save_record(&self, project_id: &str, record: Record) -> Result<Record> {
        self.save_record_with_attachment(project_id, record, None, RecordImageEdit::default())
    }

    pub fn wiki_article(
        &self,
        project_id: &str,
        record_id: &str,
    ) -> Result<Option<serde_json::Value>> {
        let db = self.connection(project_id)?;
        let raw: Option<String> = db
            .query_row(
                "SELECT data FROM wiki_articles WHERE record_id=?1",
                [record_id],
                |row| row.get(0),
            )
            .optional()?;
        match raw {
            Some(raw) => Ok(Some(serde_json::from_str(&raw)?)),
            None => Ok(None),
        }
    }

    pub fn update_wiki_article<F>(
        &self,
        project_id: &str,
        record_id: &str,
        update: F,
    ) -> Result<serde_json::Value>
    where
        F: FnOnce(Option<serde_json::Value>) -> Result<serde_json::Value>,
    {
        let mut db = self.connection(project_id)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let raw: Option<String> = tx
            .query_row(
                "SELECT data FROM wiki_articles WHERE record_id=?1",
                [record_id],
                |row| row.get(0),
            )
            .optional()?;
        let current = match raw {
            Some(raw) => Some(serde_json::from_str::<serde_json::Value>(&raw)?),
            None => None,
        };
        let article = update(current)?;
        let object = article
            .as_object()
            .ok_or_else(|| invalid("Статья энциклопедии должна быть JSON-объектом."))?;
        let proposal = object
            .get("proposal")
            .and_then(|value| value.as_object())
            .ok_or_else(|| invalid("Статья энциклопедии должна содержать proposal."))?;
        let target = proposal
            .get("record_id")
            .and_then(|value| value.as_str())
            .ok_or_else(|| invalid("В proposal отсутствует record_id."))?;
        if target != record_id {
            return Err(invalid(
                "record_id статьи не совпадает с целевой записью.",
            ));
        }
        let raw = serde_json::to_string(&article)?;
        if raw.len() > MAX_WIKI_ARTICLE_BYTES {
            return Err(invalid("Статья энциклопедии превышает допустимый размер."));
        }
        tx.execute(
            "INSERT INTO wiki_articles (record_id, data) VALUES (?1, ?2)
             ON CONFLICT(record_id) DO UPDATE SET data=excluded.data",
            params![record_id, raw],
        )?;
        tx.commit()?;
        Ok(article)
    }

    pub fn save_record_from_fragment(
        &self,
        project_id: &str,
        record: Record,
        title: String,
        fragment: String,
    ) -> Result<Record> {
        self.save_record_with_attachment(
            project_id,
            record,
            Some((title, fragment)),
            RecordImageEdit::default(),
        )
    }

    pub fn save_record_with_attachment(
        &self,
        project_id: &str,
        mut record: Record,
        fragment: Option<(String, String)>,
        image: RecordImageEdit<'_>,
    ) -> Result<Record> {
        if fragment.is_some() && !record.id.is_empty() {
            return Err(invalid("Фрагмент можно прикрепить к новой карточке."));
        }
        let mut db = self.connection(project_id)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some((title, body)) = fragment {
            let source = write_source(&tx, title, body)?;
            record.source_id = Some(source.id);
            record.source_paragraph = Some(1);
        }
        let record = write_record(&tx, record)?;
        for id in image.remove {
            tx.execute(
                "DELETE FROM record_gallery WHERE record_id=?1 AND id=?2",
                params![record.id, id],
            )?;
        }
        for asset in image.add {
            if asset.image.is_empty()
                || asset.image.len() > MAX_RECORD_IMAGE_BYTES
                || asset.thumbnail.is_empty()
                || asset.thumbnail.len() > 128 * 1024
                || asset.preview.is_empty()
                || asset.preview.len() > 4 * 1024 * 1024
            {
                return Err(invalid("Не удалось сохранить изображение карточки."));
            }
            tx.execute(
                "INSERT INTO record_gallery(record_id,image,thumbnail,preview) VALUES(?1,?2,?3,?4)",
                params![record.id, asset.image, asset.thumbnail, asset.preview],
            )?;
        }
        tx.commit()?;
        Ok(record)
    }

    pub fn record_image(
        &self,
        project_id: &str,
        record_id: &str,
        image_id: i64,
    ) -> Result<Option<Vec<u8>>> {
        Ok(self
            .connection(project_id)?
            .query_row(
                "SELECT image FROM record_gallery WHERE record_id=?1 AND id=?2",
                params![record_id, image_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn record_previews(
        &self,
        project_id: &str,
        record_id: &str,
    ) -> Result<Vec<(i64, Vec<u8>)>> {
        query_all(
            &self.connection(project_id)?,
            "SELECT id,COALESCE(preview,image) FROM record_gallery WHERE record_id=?1 ORDER BY id",
            [record_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }

    pub fn record_thumbnails(
        &self,
        project_id: &str,
        record_id: Option<&str>,
    ) -> Result<Vec<RecordThumbnail>> {
        let query = if record_id.is_some() {
            "SELECT record_id,id,thumbnail FROM record_gallery WHERE record_id=?1 ORDER BY id"
        } else {
            "SELECT record_id,id,thumbnail FROM record_gallery ORDER BY record_id,id"
        };
        query_all(
            &self.connection(project_id)?,
            query,
            rusqlite::params_from_iter(record_id),
            |row| {
                Ok(RecordThumbnail {
                    record_id: row.get(0)?,
                    image_id: row.get(1)?,
                    bytes: row.get(2)?,
                })
            },
        )
    }

    pub fn create_subcategory(
        &self,
        project_id: &str,
        kind: Kind,
        custom_type_id: Option<&str>,
        name: String,
    ) -> Result<Subcategory> {
        let mut db = self.connection(project_id)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let category = write_subcategory(&tx, kind, custom_type_id, name)?;
        tx.commit()?;
        Ok(category)
    }

    pub fn create_record_type(
        &self,
        project_id: &str,
        base_kind: Kind,
        name: String,
    ) -> Result<CustomRecordType> {
        let name = required(name, 80, "Введите название типа записи.")?;
        let key = catalog_key(&name);
        if Kind::ALL
            .iter()
            .any(|kind| key == catalog_key(kind.label()))
        {
            return Err(invalid("Это название уже используется встроенным типом."));
        }
        let mut db = self.connection(project_id)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO custom_record_types (id,name,name_key,base_kind) VALUES (?1,?2,?3,?4)
             ON CONFLICT(name_key) DO NOTHING",
            params![Uuid::new_v4().to_string(), name, key, base_kind.as_str()],
        )?;
        let entry = tx.query_row(
            "SELECT id,name,base_kind FROM custom_record_types WHERE name_key=?1",
            [&key],
            read_custom_record_type,
        )?;
        if entry.base_kind != base_kind {
            return Err(invalid(
                "Тип с таким названием уже создан с другой основой.",
            ));
        }
        tx.commit()?;
        Ok(entry)
    }

    pub fn create_tag(&self, project_id: &str, name: String) -> Result<String> {
        let name = required(name, 80, "Введите название тега.")?;
        let mut db = self.connection(project_id)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let tag = register_tag(&tx, &name)?;
        tx.commit()?;
        Ok(tag)
    }

    pub fn set_archived(&self, project_id: &str, id: &str, archived: bool) -> Result<()> {
        let mut db = self.connection(project_id)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut record = load_record(&tx, id)?.ok_or_else(|| invalid("Запись не найдена."))?;
        record.archived = archived;
        write_record(&tx, record)?;
        tx.commit()?;
        Ok(())
    }

    pub fn save_relation(&self, project_id: &str, relation: Relation) -> Result<Relation> {
        let mut db = self.connection(project_id)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let relation = write_relation(&tx, relation)?;
        tx.commit()?;
        Ok(relation)
    }

    pub fn remove_relation(&self, project_id: &str, id: &str) -> Result<()> {
        let mut db = self.connection(project_id)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(before) = load_relation(&tx, id)? {
            tx.execute("DELETE FROM relations WHERE id = ?1", [id])?;
            journal::<Relation>(&tx, "relation", id, Some(&before), None)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn search(&self, project_id: &str, term: &str) -> Result<Vec<String>> {
        let query = fold(term)
            .split(|character: char| !character.is_alphanumeric())
            .filter(|part| !part.is_empty())
            .take(16)
            .map(|part| format!("\"{part}\"*"))
            .collect::<Vec<_>>()
            .join(" AND ");
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let db = self.connection(project_id)?;
        query_all(
            &db,
            "SELECT record_id FROM record_search WHERE record_search MATCH ?1 ORDER BY rank",
            [query],
            |row| row.get(0),
        )
    }

    pub fn import_source(
        &self,
        project_id: &str,
        title: String,
        body: String,
    ) -> Result<SourceInfo> {
        let mut db = self.connection(project_id)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let info = write_source(&tx, title, body)?;
        tx.commit()?;
        Ok(info)
    }

    pub fn apply_reviewed_analysis(
        &self,
        project_id: &str,
        title: String,
        body: String,
        reviewed: ReviewedAnalysis,
    ) -> Result<AppliedAnalysis> {
        self.store_analysis(project_id, title, body, reviewed, false, None, None)
    }

    pub fn append_reviewed_analysis(
        &self,
        project_id: &str,
        title: String,
        body: String,
        reviewed: ReviewedAnalysis,
    ) -> Result<AppliedAnalysis> {
        self.store_analysis(project_id, title, body, reviewed, true, None, None)
    }

    pub fn append_reviewed_analysis_to_source(
        &self,
        project_id: &str,
        source_id: &str,
        body: String,
        reviewed: ReviewedAnalysis,
    ) -> Result<AppliedAnalysis> {
        self.store_analysis(
            project_id,
            String::new(),
            body,
            reviewed,
            true,
            Some(source_id),
            None,
        )
    }

    pub(crate) fn store_analysis(
        &self,
        project_id: &str,
        title: String,
        body: String,
        reviewed: ReviewedAnalysis,
        append: bool,
        source_id: Option<&str>,
        draft: Option<(&str, &HashSet<String>)>,
    ) -> Result<AppliedAnalysis> {
        if reviewed.records.is_empty()
            && reviewed.facts.is_empty()
            && reviewed.tags.is_empty()
            && (!append || reviewed.relations.is_empty())
            && (draft.is_none() || reviewed.references.is_empty())
        {
            return Err(invalid(
                "Отметьте хотя бы одну карточку, связь, тег или новое сведение.",
            ));
        }
        let mut db = self.connection(project_id)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let paragraphs: Vec<_> = body
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(str::trim)
            .collect();
        let source = if let Some(id) = source_id {
            tx.query_row(
                "SELECT id,title,paragraph_count FROM sources WHERE id=?1 AND body=?2",
                params![id, body],
                read_source_info,
            )
            .optional()?
            .ok_or_else(|| {
                invalid("Источник изменился или удалён. Запустите анализ источника заново.")
            })?
        } else {
            write_source(&tx, title, body.clone())?
        };
        let already_applied: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM records WHERE source_id=?1)",
            [&source.id],
            |row| row.get(0),
        )?;
        if already_applied && !append {
            return Err(invalid(
                "В проекте уже есть карточки, привязанные к этому источнику.",
            ));
        }
        let mut names: HashSet<(String, String)> =
            query_all(&tx, "SELECT kind,title FROM records", [], |row| {
                Ok((row.get(0)?, catalog_key(&row.get::<_, String>(1)?)))
            })?
            .into_iter()
            .collect();
        let mut ids = HashMap::<String, String>::new();
        for reference in reviewed.references {
            check_excerpt(&paragraphs, &reference.evidence)?;
            let record = load_record(&tx, &reference.record_id)?
                .filter(|record| {
                    !record.archived
                        && record.kind == reference.kind
                        && catalog_key(&record.title) == catalog_key(&reference.title)
                })
                .ok_or_else(|| {
                    invalid("Одна из существующих карточек изменилась. Проверьте разбор заново.")
                })?;
            if reference.key.trim().is_empty() || ids.insert(reference.key, record.id).is_some() {
                return Err(invalid("У карточек должны быть разные непустые ключи."));
            }
        }
        let record_count = reviewed.records.len();
        for entry in reviewed.records {
            if entry.key.trim().is_empty() || ids.contains_key(&entry.key) {
                return Err(invalid("У карточек должны быть разные непустые ключи."));
            }
            if !names.insert((entry.kind.as_str().into(), catalog_key(&entry.title))) {
                return Err(invalid(&format!(
                    "Уже есть карточка «{}» этого типа.",
                    entry.title
                )));
            }
            let first = entry
                .evidence
                .first()
                .ok_or_else(|| invalid("Для карточки нужен фрагмент источника."))?;
            for evidence in &entry.evidence {
                check_excerpt(&paragraphs, evidence)?;
            }
            let mut supporting: Vec<_> = entry
                .evidence
                .iter()
                .map(|item| item.paragraph)
                .filter(|number| *number != first.paragraph)
                .collect();
            supporting.sort_unstable();
            supporting.dedup();
            let mut properties = entry.properties;
            if !supporting.is_empty() {
                properties.insert(
                    "Дополнительные абзацы источника".into(),
                    supporting
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                );
            }
            let category = write_subcategory(&tx, entry.kind, None, entry.subcategory)?;
            let mut timing = Timing {
                label: entry.time_label,
                year: entry.year,
                chapter: entry.chapter,
                ..Timing::default()
            };
            if let Some(relative) = entry.relative {
                if entry.kind != Kind::Event {
                    return Err(invalid("Опорное событие задаётся для карточки события."));
                }
                timing.anchor_id = Some(reviewed_id(&ids, &relative.key)?);
                timing.order = Some(relative.order);
            }
            let record = write_record(
                &tx,
                Record {
                    id: String::new(),
                    kind: entry.kind,
                    custom_type_id: None,
                    title: entry.title,
                    summary: entry.summary,
                    aliases: entry.aliases,
                    tags: entry.tags,
                    subcategory_id: Some(category.id),
                    properties,
                    facts: Vec::new(),
                    timing,
                    source_id: Some(source.id.clone()),
                    source_paragraph: Some(first.paragraph),
                    archived: false,
                    updated_at: String::new(),
                },
            )?;
            ids.insert(entry.key, record.id);
        }
        let mut before_updates = HashMap::new();
        let mut fact_count = 0;
        for item in reviewed.facts {
            let id = reviewed_id(&ids, &item.record_key)?;
            let mut claim = item.claim;
            claim.field = required(claim.field, 80, "Укажите свойство.")?;
            claim.value = required(claim.value, 1200, "Укажите значение свойства.")?;
            claim.time = claim
                .time
                .map(|value| required(value, 160, "Уточните время свойства."))
                .transpose()?;
            claim.attributed_to = claim
                .attributed_to
                .map(|value| required(value, 120, "Уточните, от кого получены сведения."))
                .transpose()?;
            if claim.evidence.is_empty()
                || (claim.status == ClaimStatus::Attributed && claim.attributed_to.is_none())
            {
                return Err(invalid(
                    "Сведению нужна цитата, а пересказу — указание говорящего.",
                ));
            }
            for excerpt in &claim.evidence {
                check_excerpt(&paragraphs, excerpt)?;
            }
            if !before_updates.contains_key(&id) {
                before_updates.insert(
                    id.clone(),
                    load_record(&tx, &id)?.ok_or_else(|| invalid("Запись не найдена."))?,
                );
            }
            fact_count += tx.execute(
                "INSERT INTO record_facts (record_id,source_id,data) VALUES (?1,?2,?3)
                 ON CONFLICT(record_id,source_id,data) DO NOTHING",
                params![id, source.id, serde_json::to_string(&claim)?],
            )?;
        }
        let mut tag_count = 0;
        for item in reviewed.tags {
            check_excerpt(&paragraphs, &item.evidence)?;
            let id = reviewed_id(&ids, &item.record_key)?;
            let mut record = load_record(&tx, &id)?.ok_or_else(|| invalid("Запись не найдена."))?;
            let name = register_tag(&tx, &item.name)?;
            if record.tags.contains(&name) {
                continue;
            }
            before_updates
                .entry(id.clone())
                .or_insert_with(|| record.clone());
            record.tags.push(name);
            tx.execute(
                "UPDATE records SET tags=?1 WHERE id=?2",
                params![serde_json::to_string(&record.tags)?, id],
            )?;
            tag_count += 1;
        }
        for (id, before) in before_updates {
            let after = load_record(&tx, &id)?.ok_or_else(|| invalid("Запись не найдена."))?;
            if before.facts != after.facts || before.tags != after.tags {
                tx.execute("UPDATE records SET updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?1", [&id])?;
                let after = load_record(&tx, &id)?.ok_or_else(|| invalid("Запись не найдена."))?;
                reindex_record(&tx, &after)?;
                journal(&tx, "record", &id, Some(&before), Some(&after))?;
            }
        }
        let mut relation_count = 0;
        for entry in reviewed.relations {
            check_excerpt(&paragraphs, &entry.evidence)?;
            let relation = Relation {
                id: String::new(),
                source_id: reviewed_id(&ids, &entry.from)?,
                target_id: reviewed_id(&ids, &entry.to)?,
                label: entry.label,
                directed: entry.directed,
                start_event_id: entry
                    .start
                    .as_deref()
                    .map(|key| reviewed_id(&ids, key))
                    .transpose()?,
                end_event_id: entry
                    .end
                    .as_deref()
                    .map(|key| reviewed_id(&ids, key))
                    .transpose()?,
                end_unknown: entry.end_unknown,
                evidence: Some(EvidenceLocation {
                    source_id: source.id.clone(),
                    paragraph: entry.evidence.paragraph,
                }),
            };
            if append {
                let evidence = relation.evidence.as_ref().unwrap();
                let existing: Vec<String> = query_all(
                    &tx,
                    "SELECT label FROM relations WHERE ((source_id=?1 AND target_id=?2)
                        OR (?3=0 AND source_id=?2 AND target_id=?1)) AND directed=?3
                     AND start_event_id IS ?4 AND end_event_id IS ?5 AND end_unknown=?6
                     AND (start_event_id IS NOT NULL OR end_event_id IS NOT NULL
                          OR (evidence_source_id=?7 AND evidence_paragraph=?8))",
                    params![
                        relation.source_id,
                        relation.target_id,
                        relation.directed,
                        relation.start_event_id,
                        relation.end_event_id,
                        relation.end_unknown,
                        evidence.source_id,
                        evidence.paragraph
                    ],
                    |row| row.get(0),
                )?;
                let label = catalog_key(&relation.label);
                if existing.iter().any(|entry| catalog_key(entry) == label) {
                    continue;
                }
            }
            let relation = write_relation(&tx, relation)?;
            if let Some(mut time) = entry.period {
                time.observation = time.observation.and_then(|key| ids.get(&key).cloned());
                tx.execute(
                    "INSERT INTO world_periods (relation_id, data) VALUES (?1,?2)",
                    params![relation.id, serde_json::to_string(&time)?],
                )?;
            }
            relation_count += 1;
        }
        if draft.is_none()
            && record_count == 0
            && relation_count == 0
            && fact_count == 0
            && tag_count == 0
        {
            return Err(invalid(
                "Отмеченные сведения, связи и теги уже есть в проекте.",
            ));
        }
        if let Some((id, keys)) = draft {
            crate::analysis_history::record_save(&tx, id, &source.id, keys, &ids)?;
        }
        tx.commit()?;
        Ok(AppliedAnalysis {
            source_id: source.id,
            paragraphs: source.paragraph_count,
            records: record_count,
            relations: relation_count,
            facts: fact_count,
            tags: tag_count,
        })
    }

    pub fn source(&self, project_id: &str, id: &str) -> Result<Source> {
        let db = self.connection(project_id)?;
        db.query_row(
            "SELECT id,title,paragraph_count,body FROM sources WHERE id = ?1",
            [id],
            |row| {
                Ok(Source {
                    info: read_source_info(row)?,
                    body: row.get(3)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| invalid("Источник не найден."))
    }
}

pub(crate) fn read_world(db: &Connection) -> Result<World> {
    Ok(World {
        project: project(db)?,
        records: query_all(db, &format!("{SELECT_RECORDS} ORDER BY updated_at DESC, id"), [], read_record)?,
        relations: query_all(db, &format!("{SELECT_RELATIONS} ORDER BY label, id"), [], read_relation)?,
        sources: query_all(db, "SELECT id,title,paragraph_count FROM sources ORDER BY rowid DESC", [], read_source_info)?,
        subcategories: query_all(
            db, "SELECT id,kind,name,custom_type_id FROM subcategories ORDER BY name_key, kind, custom_type_id",
            [], read_subcategory,
        )?,
        tags: query_all(db, "SELECT name FROM project_tags ORDER BY name_key", [], |row| row.get(0))?,
        custom_record_types: query_all(db, "SELECT id,name,base_kind FROM custom_record_types ORDER BY name_key", [], read_custom_record_type)?,
    })
}

fn open(path: &Path, create: bool) -> Result<Connection> {
    open_at_version(path, create, SCHEMA_VERSION)
}

pub(crate) fn open_at_version(path: &Path, create: bool, target: u32) -> Result<Connection> {
    let mut flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE;
    if create {
        flags |= rusqlite::OpenFlags::SQLITE_OPEN_CREATE;
    }
    let mut db = Connection::open_with_flags(path, flags)?;
    db.busy_timeout(Duration::from_secs(3))?;
    let version: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version != target {
        if version == 0 && create {
            db.pragma_update(None, "journal_mode", "WAL")?;
        }
        db.pragma_update(None, "foreign_keys", false)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version = tx.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
        if !(1..=target).contains(&version) && !(version == 0 && create) {
            return Err(invalid("Эта версия базы проекта пока не поддерживается."));
        }
        if version == 0 {
            tx.execute_batch(include_str!("../migrations/001_world.sql"))?;
        }
        if version < 2 && target >= 2 {
            migrate_catalog(&tx)?;
        }
        if version < 3 && target >= 3 {
            tx.execute_batch(include_str!("../migrations/003_relation_evidence.sql"))?;
        }
        if version < 4 && target >= 4 {
            tx.execute_batch(include_str!("../migrations/004_custom_record_types.sql"))?;
        }
        if version < 5 && target >= 5 {
            tx.execute_batch(include_str!("../migrations/005_record_facts.sql"))?;
        }
        if version < 6 && target >= 6 {
            tx.execute_batch(include_str!("../migrations/006_writing_documents.sql"))?;
        }
        if version < 7 && target >= 7 {
            tx.execute_batch(include_str!("../migrations/007_world_maps.sql"))?;
        }
        if version < 8 && target >= 8 {
            tx.execute_batch(include_str!("../migrations/008_record_images.sql"))?;
        }
        if version < 9 && target >= 9 {
            tx.execute_batch(include_str!("../migrations/009_record_gallery.sql"))?;
        }
        if version < 10 && target >= 10 {
            tx.execute_batch(include_str!("../migrations/010_analysis_drafts.sql"))?;
        }
        if version < 11 && target >= 11 {
            tx.execute_batch(include_str!("../migrations/011_encyclopedia.sql"))?;
        }
        if version < 12 && target >= 12 {
            tx.execute_batch(include_str!("../migrations/012_wiki_articles.sql"))?;
        }
        if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
            return Err(invalid("В базе проекта есть повреждённые ссылки."));
        }
        tx.pragma_update(None, "user_version", target)?;
        tx.commit()?;
    }
    db.pragma_update(None, "foreign_keys", true)?;
    Ok(db)
}

fn migrate_catalog(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(include_str!("../migrations/002_catalog.sql"))?;
    let entries = query_all(tx, "SELECT tags FROM records ORDER BY rowid", [], |row| {
        decode::<Vec<String>>(0, &row.get::<_, String>(0)?)
    })?;
    for tag in entries.into_iter().flatten() {
        let name = tag.trim();
        if !name.is_empty() {
            register_tag(tx, name)?;
        }
    }
    Ok(())
}

fn query_all<T>(
    db: &Connection,
    sql: &str,
    args: impl Params,
    read: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut stmt = db.prepare(sql)?;
    let rows = stmt.query_map(args, read)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub(crate) fn project(db: &Connection) -> Result<Project> {
    Ok(db.query_row(
        "SELECT id,name,description,sample FROM project",
        [],
        |row| {
            Ok(Project {
                id: row.get(0)?,
                name: row.get(1)?,
                description: row.get(2)?,
                sample: row.get(3)?,
            })
        },
    )?)
}

fn decode<T: DeserializeOwned>(column: usize, value: &str) -> rusqlite::Result<T> {
    serde_json::from_str(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn read_record(row: &Row<'_>) -> rusqlite::Result<Record> {
    let kind: String = row.get(1)?;
    Ok(Record {
        id: row.get(0)?,
        kind: decode(1, &format!("\"{kind}\""))?,
        custom_type_id: row.get(13)?,
        title: row.get(2)?,
        summary: row.get(3)?,
        aliases: decode(4, &row.get::<_, String>(4)?)?,
        tags: decode(5, &row.get::<_, String>(5)?)?,
        subcategory_id: row.get(12)?,
        properties: decode(6, &row.get::<_, String>(6)?)?,
        facts: decode(14, &row.get::<_, String>(14)?)?,
        timing: decode(7, &row.get::<_, String>(7)?)?,
        source_id: row.get(8)?,
        source_paragraph: row.get(9)?,
        archived: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn read_subcategory(row: &Row<'_>) -> rusqlite::Result<Subcategory> {
    let kind: String = row.get(1)?;
    Ok(Subcategory {
        id: row.get(0)?,
        kind: decode(1, &format!("\"{kind}\""))?,
        name: row.get(2)?,
        custom_type_id: row.get(3)?,
    })
}

fn read_custom_record_type(row: &Row<'_>) -> rusqlite::Result<CustomRecordType> {
    let kind: String = row.get(2)?;
    Ok(CustomRecordType {
        id: row.get(0)?,
        name: row.get(1)?,
        base_kind: decode(2, &format!("\"{kind}\""))?,
    })
}

fn check_custom_record_type(db: &Connection, kind: Kind, id: Option<&str>) -> Result<()> {
    if let Some(id) = id {
        let base: Option<String> = db
            .query_row(
                "SELECT base_kind FROM custom_record_types WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        if base.as_deref() != Some(kind.as_str()) {
            return Err(invalid(
                "Выберите тип записи из этого проекта с подходящей основой.",
            ));
        }
    }
    Ok(())
}

fn write_subcategory(
    db: &Connection,
    kind: Kind,
    custom_type_id: Option<&str>,
    name: String,
) -> Result<Subcategory> {
    let name = required(name, 80, "Введите название подкатегории.")?;
    check_custom_record_type(db, kind, custom_type_id)?;
    let key = catalog_key(&name);
    db.execute(
        "INSERT INTO subcategories (id,kind,name,name_key,custom_type_id) VALUES (?1,?2,?3,?4,?5)
         ON CONFLICT DO NOTHING",
        params![
            Uuid::new_v4().to_string(),
            kind.as_str(),
            name,
            key,
            custom_type_id
        ],
    )?;
    Ok(db.query_row(
        "SELECT id,kind,name,custom_type_id FROM subcategories WHERE kind=?1 AND name_key=?2 AND custom_type_id IS ?3",
        params![kind.as_str(), key, custom_type_id],
        read_subcategory,
    )?)
}

fn reviewed_id(ids: &HashMap<String, String>, key: &str) -> Result<String> {
    ids.get(key)
        .cloned()
        .ok_or_else(|| invalid(&format!("Нет принятой карточки с ключом «{key}».")))
}

fn check_excerpt(paragraphs: &[&str], excerpt: &Excerpt) -> Result<()> {
    let index = excerpt
        .paragraph
        .checked_sub(1)
        .and_then(|number| usize::try_from(number).ok());
    if excerpt.quote.trim().is_empty()
        || !index
            .and_then(|index| paragraphs.get(index))
            .is_some_and(|paragraph| paragraph.contains(&excerpt.quote))
    {
        return Err(invalid(&format!(
            "Цитата не совпадает с абзацем {}.",
            excerpt.paragraph
        )));
    }
    Ok(())
}

fn read_relation(row: &Row<'_>) -> rusqlite::Result<Relation> {
    let source: Option<String> = row.get(8)?;
    let paragraph: Option<u32> = row.get(9)?;
    Ok(Relation {
        id: row.get(0)?,
        source_id: row.get(1)?,
        target_id: row.get(2)?,
        label: row.get(3)?,
        directed: row.get(4)?,
        start_event_id: row.get(5)?,
        end_event_id: row.get(6)?,
        end_unknown: row.get(7)?,
        evidence: source
            .zip(paragraph)
            .map(|(source_id, paragraph)| EvidenceLocation {
                source_id,
                paragraph,
            }),
    })
}

fn read_source_info(row: &Row<'_>) -> rusqlite::Result<SourceInfo> {
    Ok(SourceInfo {
        id: row.get(0)?,
        title: row.get(1)?,
        paragraph_count: row.get(2)?,
    })
}

fn load_record(db: &Connection, id: &str) -> Result<Option<Record>> {
    Ok(db
        .query_row(
            &format!("{SELECT_RECORDS} WHERE id = ?1"),
            [id],
            read_record,
        )
        .optional()?)
}

fn load_relation(db: &Connection, id: &str) -> Result<Option<Relation>> {
    Ok(db
        .query_row(
            &format!("{SELECT_RELATIONS} WHERE id = ?1"),
            [id],
            read_relation,
        )
        .optional()?)
}

fn required(value: String, max: usize, missing: &str) -> Result<String> {
    let value = value.trim().to_owned();
    if value.is_empty() {
        return Err(invalid(missing));
    }
    if value.chars().count() > max {
        return Err(invalid(&format!("Допустимо не более {max} символов.")));
    }
    Ok(value)
}

fn trim_list(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty() && seen.insert(fold(item)))
        .collect()
}

fn fold(text: &str) -> String {
    text.to_lowercase().replace('ё', "е")
}

pub fn catalog_key(name: &str) -> String {
    fold(name.trim())
}

pub(crate) fn register_tag(db: &Connection, name: &str) -> Result<String> {
    let key = catalog_key(name);
    db.execute(
        "INSERT INTO project_tags (name_key,name) VALUES (?1,?2) ON CONFLICT(name_key) DO NOTHING",
        params![key, name],
    )?;
    Ok(db.query_row(
        "SELECT name FROM project_tags WHERE name_key=?1",
        [key],
        |row| row.get(0),
    )?)
}

fn event(db: &Connection, id: &str) -> Result<Record> {
    load_record(db, id)?
        .filter(|record| record.kind == Kind::Event)
        .ok_or_else(|| invalid("Выберите существующее опорное событие."))
}

fn check_anchor(db: &Connection, record: &Record) -> Result<()> {
    let timing = &record.timing;
    if timing
        .end_year
        .is_some_and(|end| timing.year.is_none_or(|start| end < start))
    {
        return Err(invalid("Конец периода должен быть не раньше начала."));
    }
    if timing.chapter == Some(0) {
        return Err(invalid("Номер главы должен быть больше нуля."));
    }
    if timing.anchor_id.is_some() != timing.order.is_some() {
        return Err(invalid("Укажите событие и порядок относительно него."));
    }
    let mut visited = HashSet::from([record.id.clone()]);
    let mut current = timing.anchor_id.clone();
    while let Some(id) = current {
        if !visited.insert(id.clone()) {
            return Err(invalid("Эти опорные события образуют цикл."));
        }
        current = event(db, &id)?.timing.anchor_id;
    }
    Ok(())
}

fn write_record(tx: &Transaction<'_>, mut record: Record) -> Result<Record> {
    let before = if record.id.is_empty() {
        record.id = Uuid::new_v4().to_string();
        None
    } else {
        Some(load_record(tx, &record.id)?.ok_or_else(|| invalid("Запись не найдена."))?)
    };
    record.title = required(record.title, 120, "Введите название записи.")?;
    record.summary = record.summary.trim().into();
    record.aliases = trim_list(record.aliases);
    record.tags = trim_list(record.tags);
    record
        .properties
        .retain(|key, value| !key.trim().is_empty() && !value.trim().is_empty());
    if before.as_ref().is_some_and(|old| old.kind != record.kind) {
        return Err(invalid("Основу существующей записи изменить нельзя."));
    }
    check_custom_record_type(tx, record.kind, record.custom_type_id.as_deref())?;
    if let Some(id) = &record.subcategory_id {
        let matches: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM subcategories WHERE id=?1 AND kind=?2 AND custom_type_id IS ?3)",
            params![id, record.kind.as_str(), record.custom_type_id], |row| row.get(0),
        )?;
        if !matches {
            return Err(invalid("Выберите подкатегорию для этого типа записи."));
        }
    }
    if let Some(id) = &record.source_id {
        check_evidence(tx, id, record.source_paragraph)?;
    } else if record.source_paragraph.is_some() {
        return Err(invalid("Выберите источник для фрагмента."));
    }
    if record.kind == Kind::Event {
        check_anchor(tx, &record)?;
    } else {
        record.timing = Timing::default();
    }
    for tag in &mut record.tags {
        *tag = register_tag(tx, tag)?;
    }
    tx.execute(
        "INSERT INTO records (id,kind,title,summary,aliases,tags,properties,timing,source_id,source_paragraph,archived,subcategory_id,custom_type_id)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
         ON CONFLICT(id) DO UPDATE SET title=excluded.title,summary=excluded.summary,aliases=excluded.aliases,tags=excluded.tags,
         properties=excluded.properties,timing=excluded.timing,source_id=excluded.source_id,source_paragraph=excluded.source_paragraph,
         archived=excluded.archived,subcategory_id=excluded.subcategory_id,custom_type_id=excluded.custom_type_id,
         updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')",
        params![record.id, record.kind.as_str(), record.title, record.summary,
            serde_json::to_string(&record.aliases)?, serde_json::to_string(&record.tags)?,
            serde_json::to_string(&record.properties)?, serde_json::to_string(&record.timing)?,
            record.source_id, record.source_paragraph, record.archived, record.subcategory_id, record.custom_type_id],
    )?;
    let saved = load_record(tx, &record.id)?.ok_or_else(|| invalid("Запись не сохранилась."))?;
    reindex_record(tx, &saved)?;
    journal(tx, "record", &saved.id, before.as_ref(), Some(&saved))?;
    Ok(saved)
}

pub(crate) fn reindex_record(tx: &Transaction<'_>, record: &Record) -> Result<()> {
    tx.execute("DELETE FROM record_search WHERE record_id=?1", [&record.id])?;
    if !record.archived {
        let content = [
            record.title.clone(),
            record.summary.clone(),
            record.aliases.join(" "),
            record.tags.join(" "),
            record
                .properties
                .values()
                .cloned()
                .collect::<Vec<_>>()
                .join(" "),
            record
                .facts
                .iter()
                .map(|fact| fact.claim.description())
                .collect::<Vec<_>>()
                .join(" "),
        ]
        .join(" ");
        tx.execute(
            "INSERT INTO record_search VALUES (?1,?2)",
            params![record.id, fold(&content)],
        )?;
    }
    Ok(())
}

fn write_relation(tx: &Transaction<'_>, mut relation: Relation) -> Result<Relation> {
    let before = if relation.id.is_empty() {
        relation.id = Uuid::new_v4().to_string();
        None
    } else {
        Some(load_relation(tx, &relation.id)?.ok_or_else(|| invalid("Связь не найдена."))?)
    };
    relation.label = required(relation.label, 80, "Введите тип связи.")?;
    if relation.source_id == relation.target_id {
        return Err(invalid("Выберите две разные записи."));
    }
    for id in [&relation.source_id, &relation.target_id] {
        if !load_record(tx, id)?.is_some_and(|record| !record.archived) {
            return Err(invalid("Связанные записи должны быть доступны в каталоге."));
        }
    }
    let start = relation
        .start_event_id
        .as_deref()
        .map(|id| event(tx, id))
        .transpose()?;
    let end = relation
        .end_event_id
        .as_deref()
        .map(|id| event(tx, id))
        .transpose()?;
    if let (Some(start), Some(end)) = (start, end) {
        if start.id == end.id
            || start
                .timing
                .year
                .zip(end.timing.end_year.or(end.timing.year))
                .is_some_and(|(s, e)| s > e)
        {
            return Err(invalid("Конец связи должен быть позже начала."));
        }
    }
    if relation.end_event_id.is_some() {
        relation.end_unknown = false;
    }
    if let Some(evidence) = &relation.evidence {
        check_evidence(tx, &evidence.source_id, Some(evidence.paragraph))?;
    }
    tx.execute(
        "INSERT INTO relations (id,source_id,target_id,label,directed,start_event_id,end_event_id,end_unknown,evidence_source_id,evidence_paragraph)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
         ON CONFLICT(id) DO UPDATE SET source_id=excluded.source_id,target_id=excluded.target_id,label=excluded.label,
         directed=excluded.directed,start_event_id=excluded.start_event_id,end_event_id=excluded.end_event_id,end_unknown=excluded.end_unknown,
         evidence_source_id=excluded.evidence_source_id,evidence_paragraph=excluded.evidence_paragraph",
        params![relation.id, relation.source_id, relation.target_id, relation.label,
            relation.directed, relation.start_event_id, relation.end_event_id, relation.end_unknown,
            relation.evidence.as_ref().map(|entry| &entry.source_id), relation.evidence.as_ref().map(|entry| entry.paragraph)],
    )?;
    journal(
        tx,
        "relation",
        &relation.id,
        before.as_ref(),
        Some(&relation),
    )?;
    Ok(relation)
}

fn check_evidence(db: &Connection, id: &str, paragraph: Option<u32>) -> Result<()> {
    let count: Option<u32> = db
        .query_row(
            "SELECT paragraph_count FROM sources WHERE id=?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    if !count.is_some_and(|count| paragraph.is_none_or(|number| (1..=count).contains(&number))) {
        return Err(invalid("Фрагмент источника не найден."));
    }
    Ok(())
}

fn journal<T: Serialize>(
    tx: &Transaction<'_>,
    kind: &str,
    id: &str,
    before: Option<&T>,
    after: Option<&T>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO revisions (subject_type,subject_id,previous,current) VALUES (?1,?2,?3,?4)",
        params![
            kind,
            id,
            before.map(serde_json::to_string).transpose()?,
            after.map(serde_json::to_string).transpose()?
        ],
    )?;
    Ok(())
}

pub(crate) fn write_source(
    tx: &Transaction<'_>,
    title: String,
    body: String,
) -> Result<SourceInfo> {
    let title = required(title, 180, "Введите название источника.")?;
    let body = body
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned();
    if body.is_empty() || body.len() > MAX_SOURCE_BYTES {
        return Err(invalid("Добавьте текст источника объёмом до 32 МиБ."));
    }
    if let Some(info) = tx
        .query_row(
            "SELECT id,title,paragraph_count FROM sources WHERE title=?1 AND body=?2",
            params![title, body],
            read_source_info,
        )
        .optional()?
    {
        return Ok(info);
    }
    let paragraph_count = body.lines().filter(|line| !line.trim().is_empty()).count() as u32;
    let info = SourceInfo {
        id: Uuid::new_v4().to_string(),
        title,
        paragraph_count,
    };
    tx.execute(
        "INSERT INTO sources VALUES (?1,?2,?3,?4)",
        params![info.id, info.title, body, info.paragraph_count],
    )?;
    Ok(info)
}

fn seed(tx: &Transaction<'_>, translate: &impl Fn(&str) -> String) -> Result<()> {
    let source = write_source(tx, translate("Глава 1. Первый снег"),
        translate("Эйра заметила знак Ордена на створках ворот. Закончив осмотр, она передала ключ Марену.\n\nНа рассвете гонец принёс в Вельмар известие о падении Серых ворот."))?;
    let entries = [
        ("Эйра Вальд", Kind::Character, "Наследница северного дома. Ищет причину исчезновения отца и пытается удержать союз пограничных земель.", &["Дом Вальдов", "Наследница"][..]),
        ("Марен Роу", Kind::Character, "Хранитель Серых ворот и бывший разведчик Ордена. Знает тропы через перевал лучше всех.", &["Орден Рассвета"][..]),
        ("Орден Рассвета", Kind::Organization, "Содружество дозорных, охраняющее перевалы и дороги между северными городами.", &["Дозор", "Север"][..]),
        ("Вельмар", Kind::Place, "Столица у подножия Белого хребта. Старинная крепость укрывает город от зимнего ветра.", &["Столица"][..]),
        ("Падение Серых ворот", Kind::Event, "Дозор теряет контроль над перевалом. Известие достигает столицы на рассвете.", &["Основной сюжет"][..]),
        ("Северное королевство", Kind::Country, "Союз долин и пограничных городов с общей короной и собственными законами.", &["Север"][..]),
        ("Клятва первого света", Kind::Lore, "Старинный обычай дозорных. Новая клятва приносится на открытом воздухе в первый день оттепели.", &["Обычаи"][..]),
        ("Нира Соль", Kind::Character, "Архивариус Вельмара. Хранит списки исчезнувших отрядов и умеет читать старые карты.", &["Архив"][..]),
        ("Серые ворота", Kind::Place, "Каменный проход через Белый хребет. Башни поставлены по обе стороны ущелья.", &["Перевал"][..]),
        ("Совет в Вельмаре", Kind::Event, "Дома обсуждают, кому поручить восстановление дозора после падения ворот.", &["Основной сюжет"][..]),
    ];
    let mut ids = HashMap::new();
    for (name, kind, summary, tags) in entries {
        let mut value = Record {
            id: String::new(),
            kind,
            custom_type_id: None,
            title: translate(name),
            summary: translate(summary),
            aliases: Vec::new(),
            tags: tags.iter().map(|tag| translate(tag)).collect(),
            subcategory_id: None,
            properties: Default::default(),
            facts: Vec::new(),
            timing: Timing::default(),
            source_id: None,
            source_paragraph: None,
            archived: false,
            updated_at: String::new(),
        };
        match name {
            "Эйра Вальд" => {
                value.aliases.push(translate("Наследница Вальдов"));
                value.properties.insert(
                    translate("Цель"),
                    translate("Сохранить союз пограничных домов"),
                );
                value.source_id = Some(source.id.clone());
                value.source_paragraph = Some(1);
            }
            "Падение Серых ворот" => {
                value.timing = Timing {
                    year: Some(412),
                    label: translate("Зима 412 года"),
                    chapter: Some(1),
                    ..Default::default()
                };
                value.source_id = Some(source.id.clone());
                value.source_paragraph = Some(2);
            }
            "Совет в Вельмаре" => {
                value.timing = Timing {
                    year: Some(413),
                    label: translate("Весна 413 года"),
                    chapter: Some(3),
                    ..Default::default()
                };
            }
            _ => {}
        }
        ids.insert(name, write_record(tx, value)?.id);
    }
    for (from, to, label, start, end) in [
        (
            "Эйра Вальд",
            "Марен Роу",
            "доверяет",
            None,
            Some("Падение Серых ворот"),
        ),
        (
            "Эйра Вальд",
            "Марен Роу",
            "подозревает",
            Some("Падение Серых ворот"),
            None,
        ),
        (
            "Марен Роу",
            "Орден Рассвета",
            "служил в",
            None,
            Some("Падение Серых ворот"),
        ),
        ("Эйра Вальд", "Нира Соль", "советуется с", None, None),
        ("Вельмар", "Северное королевство", "столица", None, None),
        (
            "Падение Серых ворот",
            "Серые ворота",
            "произошло в",
            None,
            None,
        ),
        ("Совет в Вельмаре", "Вельмар", "произошёл в", None, None),
    ] {
        write_relation(
            tx,
            Relation {
                id: String::new(),
                source_id: ids[from].clone(),
                target_id: ids[to].clone(),
                label: translate(label),
                directed: true,
                start_event_id: start.map(|event| ids[event].clone()),
                end_event_id: end.map(|event| ids[event].clone()),
                end_unknown: false,
                evidence: None,
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_a_project_keeps_a_reopenable_database_outside_the_project_list() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let archive = Archive::new(temp.path().to_path_buf())?;
        let project = archive.create("Удаляемый проект".into(), String::new(), false)?;
        let other = archive.create("Оставшийся проект".into(), String::new(), false)?;
        let source =
            archive.import_source(&project.id, "Источник".into(), "Сохранённый текст.".into())?;
        let deleted = archive.remove_project(&project.id)?;
        assert_eq!(archive.projects()?[0].id, other.id);
        assert_eq!(archive.projects()?.len(), 1);
        assert!(archive.world(&project.id).is_err());
        let backup = Archive::new(deleted.parent().unwrap().to_path_buf())?;
        assert_eq!(
            backup.source(&project.id, &source.id)?.body,
            "Сохранённый текст."
        );
        Ok(())
    }
    use crate::analysis::{Claim, ReviewedFact, ReviewedReference};

    #[test]
    fn migrates_a_card_image_and_keeps_it_when_adding_to_the_gallery() -> Result<()> {
        let root = std::env::temp_dir().join(format!("writer-archive-gallery-{}", Uuid::new_v4()));
        let archive = Archive::new(root.clone())?;
        let project = archive.create(String::new(), String::new(), true)?;
        let card = archive.world(&project.id)?.records.remove(0);
        {
            let db = archive.connection(&project.id)?;
            db.execute_batch("DROP TABLE wiki_articles; DROP TABLE world_reviews; DROP TABLE comic_pages; DROP TABLE world_periods; DROP TABLE record_gallery; DROP TABLE analysis_drafts;")?;
            db.execute_batch(include_str!("../migrations/008_record_images.sql"))?;
            db.execute(
                "INSERT INTO record_images(record_id,image,thumbnail) VALUES(?1,?2,?3)",
                params![card.id, b"legacy", b"legacy thumbnail"],
            )?;
            db.pragma_update(None, "user_version", 8)?;
        }

        let legacy = archive
            .record_thumbnails(&project.id, Some(&card.id))?
            .remove(0);
        assert_eq!(legacy.bytes, b"legacy thumbnail");
        assert_eq!(
            archive.record_previews(&project.id, &card.id)?,
            vec![(legacy.image_id, b"legacy".to_vec())]
        );
        let new = CardImage {
            image: b"original".to_vec(),
            thumbnail: b"new thumbnail".to_vec(),
            preview: b"new preview".to_vec(),
        };
        archive.save_record_with_attachment(
            &project.id,
            card.clone(),
            None,
            RecordImageEdit {
                remove: &[],
                add: &[new],
            },
        )?;
        let images = archive.record_thumbnails(&project.id, Some(&card.id))?;
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].image_id, legacy.image_id);
        assert_eq!(
            archive.record_image(&project.id, &card.id, images[1].image_id)?,
            Some(b"original".to_vec())
        );

        archive.save_record_with_attachment(
            &project.id,
            card.clone(),
            None,
            RecordImageEdit {
                remove: &[legacy.image_id],
                add: &[],
            },
        )?;
        assert_eq!(
            archive.record_thumbnails(&project.id, Some(&card.id))?[0].image_id,
            images[1].image_id
        );
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn keeps_new_observations_of_a_link_without_duplicating_the_same_citation() -> Result<()> {
        use crate::analysis::{ReviewedReference, ReviewedRelation};

        let root = std::env::temp_dir().join(format!("writer-archive-{}", Uuid::new_v4()));
        let archive = Archive::new(root.clone())?;
        let project = archive.create("Проверка источников связей".into(), String::new(), true)?;
        let world = archive.world(&project.id)?;
        let body = "Стороны подтвердили договор.";
        let evidence = Excerpt {
            paragraph: 1,
            quote: body.into(),
        };
        let reference = |key: &str, record: &Record| ReviewedReference {
            key: key.into(),
            record_id: record.id.clone(),
            kind: record.kind,
            title: record.title.clone(),
            evidence: evidence.clone(),
        };
        let packet = |from: &str, to: &str, label: &str| ReviewedAnalysis {
            records: Vec::new(),
            facts: Vec::new(),
            tags: Vec::new(),
            references: vec![
                reference("a", &world.records[0]),
                reference("b", &world.records[1]),
            ],
            relations: vec![ReviewedRelation {
                period: None,
                from: from.into(),
                to: to.into(),
                label: label.into(),
                directed: false,
                start: None,
                end: None,
                end_unknown: true,
                evidence: evidence.clone(),
            }],
        };
        assert_eq!(
            archive
                .append_reviewed_analysis(
                    &project.id,
                    "Глава 1".into(),
                    body.into(),
                    packet("a", "b", "Договор")
                )?
                .relations,
            1
        );
        assert!(archive
            .append_reviewed_analysis(
                &project.id,
                "Глава 1".into(),
                body.into(),
                packet("b", "a", "ДОГОВОР")
            )
            .is_err());
        assert_eq!(
            archive
                .append_reviewed_analysis(
                    &project.id,
                    "Глава 2".into(),
                    body.into(),
                    packet("a", "b", "Договор")
                )?
                .relations,
            1
        );
        let result = archive.world(&project.id)?;
        assert_eq!(result.relations.len(), world.relations.len() + 2);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn appends_individual_facts_to_existing_card_with_evidence_and_no_overwrite() -> Result<()> {
        let root = std::env::temp_dir().join(format!("writer-archive-{}", Uuid::new_v4()));
        let archive = Archive::new(root.clone())?;
        let project = archive.create(String::new(), String::new(), true)?;
        let card = archive
            .world(&project.id)?
            .records
            .into_iter()
            .find(|record| record.title == "Эйра Вальд")
            .unwrap();
        let body = "Весной Эйра уехала в Каменный Порт.\nОсенью Эйра вернулась в Вельмар.";
        let evidence = |paragraph, quote: &str| Excerpt {
            paragraph,
            quote: quote.into(),
        };
        let fact = |key: &str, value: &str, time: &str, proof| ReviewedFact {
            key: key.into(),
            record_key: "existing".into(),
            claim: Claim {
                questions: vec![],
                period: None,
                field: "Место".into(),
                value: value.into(),
                time: Some(time.into()),
                status: ClaimStatus::Stated,
                attributed_to: None,
                evidence: vec![proof],
            },
        };
        let reviewed = ReviewedAnalysis {
            records: vec![],
            relations: vec![],
            references: vec![ReviewedReference {
                key: "existing".into(),
                record_id: card.id.clone(),
                kind: card.kind,
                title: card.title.clone(),
                evidence: evidence(1, "Эйра"),
            }],
            facts: vec![
                fact(
                    "fact-1",
                    "Каменный Порт",
                    "весной",
                    evidence(1, "уехала в Каменный Порт"),
                ),
                fact(
                    "fact-2",
                    "Вельмар",
                    "осенью",
                    evidence(2, "вернулась в Вельмар"),
                ),
            ],
            tags: vec![crate::analysis::ReviewedTag {
                key: "tag-1".into(),
                record_key: "existing".into(),
                name: "Путешествие".into(),
                evidence: evidence(1, "уехала в Каменный Порт"),
            }],
        };
        let mut bad = reviewed.clone();
        bad.facts[1].claim.evidence[0].paragraph = 1;
        assert!(archive
            .append_reviewed_analysis(&project.id, "Глава".into(), body.into(), bad)
            .is_err());
        assert!(archive
            .world(&project.id)?
            .records
            .iter()
            .all(|record| record.facts.is_empty()));
        let applied = archive.append_reviewed_analysis(
            &project.id,
            "Глава".into(),
            body.into(),
            reviewed.clone(),
        )?;
        assert_eq!(
            (
                applied.records,
                applied.relations,
                applied.facts,
                applied.tags
            ),
            (0, 0, 2, 1)
        );
        let mut saved = archive
            .world(&project.id)?
            .records
            .into_iter()
            .find(|record| record.id == card.id)
            .unwrap();
        assert_eq!(saved.properties, card.properties);
        assert!(saved.tags.contains(&"Путешествие".to_string()));
        assert!(card.tags.iter().all(|tag| saved.tags.contains(tag)));
        assert_eq!(
            saved
                .facts
                .iter()
                .map(|fact| fact.claim.value.as_str())
                .collect::<Vec<_>>(),
            ["Каменный Порт", "Вельмар"]
        );
        assert_eq!(saved.facts[1].source_id, applied.source_id);
        assert_eq!(saved.facts[1].claim.evidence[0].paragraph, 2);
        assert_eq!(
            archive.search(&project.id, "Каменный Порт")?,
            vec![card.id.clone()]
        );
        // A form loaded before analysis does not contain the new facts.
        saved.facts.clear();
        saved.summary = "Ручное уточнение.".into();
        assert_eq!(archive.save_record(&project.id, saved)?.facts.len(), 2);
        assert!(archive
            .append_reviewed_analysis(&project.id, "Глава".into(), body.into(), reviewed)
            .is_err());
        fs::remove_file(archive.path(&project.id)?)?;
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn archives_and_restores_records_with_search_and_relationships() {
        let root = std::env::temp_dir().join(format!("writer-archive-{}", Uuid::new_v4()));
        let archive = Archive::new(root.clone()).unwrap();
        let demo = archive.create(String::new(), String::new(), true).unwrap();
        let original = archive.world(&demo.id).unwrap();
        assert_eq!(archive.projects().unwrap().len(), 1);
        let character = original
            .records
            .iter()
            .find(|entry| entry.title == "Эйра Вальд")
            .unwrap();
        assert_eq!(
            archive.search(&demo.id, "наследница Вальдов").unwrap(),
            vec![character.id.clone()]
        );
        archive.set_archived(&demo.id, &character.id, true).unwrap();
        assert!(archive
            .search(&demo.id, "наследница Вальдов")
            .unwrap()
            .is_empty());
        assert_eq!(
            archive.world(&demo.id).unwrap().relations.len(),
            original.relations.len()
        );
        archive
            .set_archived(&demo.id, &character.id, false)
            .unwrap();
        let reopened = Archive::new(root.clone()).unwrap();
        assert_eq!(
            reopened.search(&demo.id, "наследница Вальдов").unwrap(),
            vec![character.id.clone()]
        );
        assert_eq!(
            reopened
                .source(&demo.id, character.source_id.as_deref().unwrap())
                .unwrap()
                .info
                .paragraph_count,
            2
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_reversed_period_and_self_link_without_writing() {
        let root = std::env::temp_dir().join(format!("writer-archive-{}", Uuid::new_v4()));
        let archive = Archive::new(root.clone()).unwrap();
        let demo = archive.create(String::new(), String::new(), true).unwrap();
        let world = archive.world(&demo.id).unwrap();
        let mut event = world
            .records
            .iter()
            .find(|entry| entry.kind == Kind::Event)
            .unwrap()
            .clone();
        event.timing.end_year = Some(event.timing.year.unwrap() - 1);
        assert!(archive.save_record(&demo.id, event).is_err());
        let mut relation = world.relations[0].clone();
        relation.target_id = relation.source_id.clone();
        assert!(archive.save_relation(&demo.id, relation).is_err());
        assert_eq!(
            archive.world(&demo.id).unwrap().relations.len(),
            world.relations.len()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn migrates_project_tags_and_validates_subcategory_assignments() -> Result<()> {
        let root = std::env::temp_dir().join(format!("writer-archive-{}", Uuid::new_v4()));
        let archive = Archive::new(root.clone())?;
        let id = Uuid::new_v4().to_string();
        let path = archive.path(&id)?;
        let legacy = Connection::open(&path)?;
        legacy.execute_batch(include_str!("../migrations/001_world.sql"))?;
        legacy.pragma_update(None, "user_version", 1)?;
        legacy.execute(
            "INSERT INTO project VALUES (?1, 'Старый мир', '', 0)",
            [&id],
        )?;
        legacy.execute(
            "INSERT INTO records (id,kind,title,summary,aliases,tags,properties,timing)
             VALUES ('lyra','character','Лира','','[]',?1,'{}',?2)",
            params![
                serde_json::to_string(&["Звёзды", "Пролог"])?,
                serde_json::to_string(&Timing::default())?
            ],
        )?;
        legacy.execute(
            "INSERT INTO record_search VALUES ('lyra', 'лира звезды пролог')",
            [],
        )?;
        assert_eq!(archive.projects()?.len(), 1);
        assert_eq!(
            legacy.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?,
            1
        );
        drop(legacy);

        let migrated = archive.world(&id)?;
        assert_eq!(migrated.tags, ["Звёзды", "Пролог"]);
        let mut record = migrated.records[0].clone();
        assert!(record.subcategory_id.is_none());
        assert_eq!(record.tags, ["Звёзды", "Пролог"]);
        assert_eq!(archive.search(&id, "звезды")?, ["lyra"]);

        let category = archive.create_subcategory(&id, Kind::Character, None, "Капитаны".into())?;
        let duplicate =
            archive.create_subcategory(&id, Kind::Character, None, " капитаны ".into())?;
        assert_eq!(category.id, duplicate.id);
        let other_kind =
            archive.create_subcategory(&id, Kind::Organization, None, "Капитаны".into())?;
        assert_ne!(category.id, other_kind.id);
        assert_eq!(archive.create_tag(&id, " звезды ".into())?, "Звёзды");
        archive.create_tag(&id, "Без карточки".into())?;
        record.tags = vec!["звезды".into(), "Звёзды".into(), "Поворот".into()];
        record.subcategory_id = Some(other_kind.id);
        assert!(archive.save_record(&id, record.clone()).is_err());
        assert_eq!(archive.world(&id)?.records[0].tags, ["Звёзды", "Пролог"]);
        assert!(!archive.world(&id)?.tags.contains(&"Поворот".into()));

        record.subcategory_id = Some(category.id.clone());
        let saved = archive.save_record(&id, record)?;
        assert_eq!(saved.tags, ["Звёзды", "Поворот"]);
        assert_eq!(archive.search(&id, "поворот")?, ["lyra"]);
        archive.set_archived(&id, &saved.id, true)?;
        let reopened = archive.world(&id)?;
        assert_eq!(
            reopened.records[0].subcategory_id.as_deref(),
            Some(category.id.as_str())
        );
        assert_eq!(
            reopened.tags,
            ["Без карточки", "Звёзды", "Поворот", "Пролог"]
        );
        let mut detached = reopened.records[0].clone();
        detached.subcategory_id = None;
        detached.tags.clear();
        archive.save_record(&id, detached)?;
        assert!(archive.world(&id)?.records[0].subcategory_id.is_none());
        assert_eq!(archive.world(&id)?.tags, reopened.tags);

        let isolated = archive.create("Другой мир".into(), String::new(), false)?;
        let other = archive.world(&isolated.id)?;
        assert!(other.subcategories.is_empty() && other.tags.is_empty());
        fs::remove_file(archive.path(&isolated.id)?)?;
        fs::remove_file(path)?;
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn reviewed_analysis_checks_evidence_and_rolls_back_as_a_batch() -> Result<()> {
        let root = std::env::temp_dir().join(format!("writer-archive-{}", Uuid::new_v4()));
        let archive = Archive::new(root.clone())?;
        let project = archive.create("Проверка".into(), String::new(), false)?;
        let body = "Эра жила в Альбе.\n\nПозднее она уехала из Альбы.";
        let make_review = |quote: &str| {
            serde_json::from_value::<ReviewedAnalysis>(serde_json::json!({
                "records": [
                    {"key": "era", "kind": "character", "title": "Эра",
                     "summary": "Жила в Альбе", "subcategory": "Персонажи",
                     "evidence": [{"paragraph": 1, "quote": "Эра жила в Альбе"}]},
                    {"key": "alba", "kind": "place", "title": "Альба",
                     "summary": "Место жизни Эры", "subcategory": "Города",
                     "evidence": [{"paragraph": 1, "quote": "в Альбе"}]}
                ],
                "relations": [{
                    "from": "era", "to": "alba", "label": "жила в", "directed": true,
                    "evidence": {"paragraph": 1, "quote": quote}
                }]
            }))
        };
        assert!(archive
            .apply_reviewed_analysis(
                &project.id,
                "Текст".into(),
                body.into(),
                make_review("цитата вне источника")?
            )
            .is_err());
        let world = archive.world(&project.id)?;
        assert!(
            world.records.is_empty() && world.sources.is_empty() && world.subcategories.is_empty()
        );
        let result = archive.apply_reviewed_analysis(
            &project.id,
            "Текст".into(),
            body.into(),
            make_review("жила в Альбе")?,
        )?;
        assert_eq!(result.paragraphs, 2);
        assert_eq!(result.records, 2);
        assert_eq!(result.relations, 1);
        let world = archive.world(&project.id)?;
        assert_eq!(
            world.relations[0].evidence.as_ref().unwrap().source_id,
            result.source_id
        );
        assert_eq!(world.relations[0].evidence.as_ref().unwrap().paragraph, 1);
        assert!(archive
            .apply_reviewed_analysis(
                &project.id,
                "Текст".into(),
                body.into(),
                make_review("жила в Альбе")?
            )
            .is_err());
        fs::remove_file(archive.path(&project.id)?)?;
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn custom_record_types_migrate_and_scope_subcategories_per_project() -> Result<()> {
        let root = std::env::temp_dir().join(format!("writer-archive-{}", Uuid::new_v4()));
        let archive = Archive::new(root.clone())?;
        let id = Uuid::new_v4().to_string();
        let path = archive.path(&id)?;
        let old = Connection::open(&path)?;
        old.execute_batch(include_str!("../migrations/001_world.sql"))?;
        old.execute_batch(include_str!("../migrations/002_catalog.sql"))?;
        old.execute_batch(include_str!("../migrations/003_relation_evidence.sql"))?;
        old.pragma_update(None, "user_version", 3)?;
        old.execute("INSERT INTO project VALUES (?1,'Мир','','0')", [&id])?;
        old.execute(
            "INSERT INTO subcategories VALUES ('old','lore','Редкости','редкости')",
            [],
        )?;
        old.execute(
            "INSERT INTO records (id,kind,title,summary,aliases,tags,properties,timing,subcategory_id)
             VALUES ('ring','lore','Кольцо','Описание','[]','[]','{}',?1,'old')",
            [serde_json::to_string(&Timing::default())?],
        )?;
        drop(old);

        let world = archive.world(&id)?;
        assert!(world.custom_record_types.is_empty());
        assert_eq!(world.records[0].subcategory_id.as_deref(), Some("old"));
        let custom = archive.create_record_type(&id, Kind::Lore, "Артефакт".into())?;
        assert_eq!(
            archive
                .create_record_type(&id, Kind::Lore, " АРТЕФАКТ ".into())?
                .id,
            custom.id
        );
        assert!(archive
            .create_record_type(&id, Kind::Event, "Артефакт".into())
            .is_err());
        assert!(archive
            .create_record_type(&id, Kind::Lore, "Лор".into())
            .is_err());
        let category =
            archive.create_subcategory(&id, Kind::Lore, Some(&custom.id), "Редкости".into())?;
        assert_ne!(category.id, "old");
        let mut record = world.records[0].clone();
        record.custom_type_id = Some(custom.id.clone());
        assert!(archive.save_record(&id, record.clone()).is_err());
        record.subcategory_id = Some(category.id);
        let saved = archive.save_record(&id, record)?;
        assert_eq!(saved.id, "ring");
        assert_eq!(saved.kind, Kind::Lore);
        assert_eq!(saved.custom_type_id.as_deref(), Some(custom.id.as_str()));
        archive.set_archived(&id, &saved.id, true)?;
        let reloaded = archive.world(&id)?;
        assert!(reloaded.records[0].archived);
        assert_eq!(reloaded.records[0].custom_type_id, saved.custom_type_id);
        let other = archive.create("Другой мир".into(), String::new(), false)?;
        assert!(archive.world(&other.id)?.custom_record_types.is_empty());
        assert!(archive
            .create_subcategory(&other.id, Kind::Lore, Some(&custom.id), "Редкости".into())
            .is_err());
        fs::remove_file(archive.path(&other.id)?)?;
        fs::remove_file(path)?;
        fs::remove_dir(root)?;
        Ok(())
    }
}
