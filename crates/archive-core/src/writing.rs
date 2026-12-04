use crate::storage::{invalid, Archive, Result, MAX_SOURCE_BYTES};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_DOCUMENT_BYTES: usize = MAX_SOURCE_BYTES;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentKind {
    #[default]
    Manuscript,
    Note,
}

impl DocumentKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Manuscript => "Рукопись",
            Self::Note => "Заметка",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Manuscript => "manuscript",
            Self::Note => "note",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentInfo {
    pub id: String,
    pub title: String,
    pub folder: String,
    pub kind: DocumentKind,
    pub author: String,
    pub language: String,
    pub archived: bool,
    pub revision: i64,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WritingDocument {
    pub info: DocumentInfo,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentContent {
    pub title: String,
    pub folder: String,
    pub author: String,
    pub language: String,
    pub body: String,
    pub kind: DocumentKind,
}

impl Default for DocumentContent {
    fn default() -> Self {
        Self {
            title: String::new(),
            folder: String::new(),
            author: String::new(),
            language: "ru".into(),
            body: String::new(),
            kind: DocumentKind::default(),
        }
    }
}

impl WritingDocument {
    pub fn content(&self) -> DocumentContent {
        DocumentContent {
            title: self.info.title.clone(),
            folder: self.info.folder.clone(),
            author: self.info.author.clone(),
            language: self.info.language.clone(),
            body: self.body.clone(),
            kind: self.info.kind,
        }
    }
}

impl DocumentContent {
    pub fn normalize(&mut self) -> Result<()> {
        self.title = self.title.trim().to_owned();
        self.folder = self.folder.trim().to_owned();
        self.author = self.author.trim().to_owned();
        if self.title.is_empty() {
            self.title = "Без названия".into();
        }
        if self.title.chars().count() > 150
            || self.folder.chars().count() > 120
            || self.author.chars().count() > 120
        {
            return Err(invalid(
                "Название должно быть до 150 символов, папка и имя автора — до 120.",
            ));
        }
        if !matches!(self.language.as_str(), "ru" | "en") {
            return Err(invalid("Выберите язык текста в редакторе."));
        }
        self.body = self.body.replace("\r\n", "\n").replace('\r', "\n");
        if self.body.len() > MAX_SOURCE_BYTES || self.body.contains('\0') {
            return Err(invalid(
                "Документ должен занимать до 8 МиБ текста без нулевых символов.",
            ));
        }
        Ok(())
    }
}

const COLUMNS: &str = "id,title,folder,kind,author,language,archived,revision,updated_at";

fn read_info(row: &Row<'_>) -> rusqlite::Result<DocumentInfo> {
    Ok(DocumentInfo {
        id: row.get(0)?,
        title: row.get(1)?,
        folder: row.get(2)?,
        kind: if row.get_ref(3)?.as_str()? == "note" {
            DocumentKind::Note
        } else {
            DocumentKind::Manuscript
        },
        author: row.get(4)?,
        language: row.get(5)?,
        archived: row.get(6)?,
        revision: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn read_document(row: &Row<'_>) -> rusqlite::Result<WritingDocument> {
    Ok(WritingDocument {
        info: read_info(row)?,
        body: row.get(9)?,
    })
}

fn load(db: &rusqlite::Connection, id: &str) -> Result<WritingDocument> {
    db.query_row(
        &format!("SELECT {COLUMNS},body FROM writing_documents WHERE id=?1"),
        [id],
        read_document,
    )
    .optional()?
    .ok_or_else(|| invalid("Документ не найден."))
}

impl Archive {
    pub fn writing_documents(&self, project: &str, search: &str) -> Result<Vec<DocumentInfo>> {
        let db = self.connection(project)?;
        let terms = search
            .split(|c: char| !c.is_alphanumeric())
            .filter(|term| !term.is_empty())
            .take(12)
            .map(|term| format!("\"{}\"*", term.chars().take(80).collect::<String>()))
            .collect::<Vec<_>>()
            .join(" AND ");
        let predicate = if terms.is_empty() {
            ""
        } else {
            "WHERE rowid IN (SELECT rowid FROM writing_search WHERE writing_search MATCH ?1)"
        };
        let sql = format!(
            "SELECT {COLUMNS} FROM writing_documents {predicate} ORDER BY updated_at DESC,id"
        );
        let mut query = db.prepare(&sql)?;
        let terms = std::iter::once(terms).filter(|term| !term.is_empty());
        let rows = query.query_map(rusqlite::params_from_iter(terms), read_info)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn writing_document(&self, project: &str, id: &str) -> Result<WritingDocument> {
        load(&self.connection(project)?, id)
    }

    pub fn create_writing_document(
        &self,
        project: &str,
        mut content: DocumentContent,
    ) -> Result<WritingDocument> {
        content.normalize()?;
        let id = Uuid::new_v4().to_string();
        let mut db = self.connection(project)?;
        let tx = db.transaction()?;
        tx.execute("INSERT INTO writing_documents(id,kind,title,folder,author,language,body) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![id, content.kind.key(), content.title, content.folder, content.author, content.language, content.body])?;
        let saved = load(&tx, &id)?;
        tx.commit()?;
        Ok(saved)
    }

    pub fn update_writing_document(
        &self,
        project: &str,
        id: &str,
        revision: i64,
        mut content: DocumentContent,
    ) -> Result<WritingDocument> {
        content.normalize()?;
        let mut db = self.connection(project)?;
        let tx = db.transaction()?;
        let updated = tx.execute("UPDATE writing_documents SET kind=?1,title=?2,folder=?3,author=?4,language=?5,body=?6,
            revision=revision+1,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?7 AND revision=?8 AND archived=0",
            params![content.kind.key(), content.title, content.folder, content.author, content.language, content.body, id, revision])?;
        if updated == 0 {
            return Err(invalid("Версия документа изменилась. Сохраните текущий текст отдельно перед повторным открытием."));
        }
        let saved = load(&tx, id)?;
        tx.commit()?;
        Ok(saved)
    }

    pub fn archive_writing_document(
        &self,
        project: &str,
        id: &str,
        revision: i64,
        archived: bool,
    ) -> Result<WritingDocument> {
        let mut db = self.connection(project)?;
        let tx = db.transaction()?;
        let updated = tx.execute(
            "UPDATE writing_documents SET archived=?1,revision=revision+1,
            updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?2 AND revision=?3",
            params![archived, id, revision],
        )?;
        if updated == 0 {
            return Err(invalid("Документ изменился. Откройте его заново."));
        }
        let saved = load(&tx, id)?;
        tx.commit()?;
        Ok(saved)
    }

    pub fn delete_writing_document(&self, project: &str, id: &str, revision: i64) -> Result<()> {
        let db = self.connection(project)?;
        let removed = db.execute(
            "DELETE FROM writing_documents WHERE id=?1 AND revision=?2",
            params![id, revision],
        )?;
        if removed == 0 {
            return Err(invalid("Документ изменился. Откройте его заново."));
        }
        Ok(())
    }
}
