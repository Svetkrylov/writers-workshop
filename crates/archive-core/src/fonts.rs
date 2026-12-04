use crate::storage::{Error, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use std::{path::PathBuf, time::Duration};
use uuid::Uuid;

const MAX_FONT_BYTES: usize = 12 * 1024 * 1024;

#[derive(Serialize)]
pub struct FontInfo {
    pub id: String,
    pub name: String,
}

pub struct FontLibrary {
    database: PathBuf,
}

impl FontLibrary {
    pub fn new(database: PathBuf) -> Self {
        Self { database }
    }

    fn connect(&self) -> Result<Connection> {
        let connection = Connection::open(&self.database)?;
        connection.busy_timeout(Duration::from_secs(3))?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS fonts (id TEXT PRIMARY KEY, name TEXT NOT NULL, data BLOB NOT NULL)",
        )?;
        Ok(connection)
    }

    pub fn list(&self) -> Result<Vec<FontInfo>> {
        if !self.database.exists() {
            return Ok(Vec::new());
        }
        let connection = self.connect()?;
        let mut statement = connection.prepare("SELECT id, name FROM fonts ORDER BY name, id")?;
        let fonts = statement.query_map([], |row| {
            Ok(FontInfo {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })?;
        Ok(fonts.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add(&self, name: &str, data: &[u8]) -> Result<FontInfo> {
        let name: String = name
            .trim()
            .chars()
            .filter(|character| !character.is_control())
            .take(100)
            .collect();
        if name.is_empty()
            || data.len() < 12
            || data.len() > MAX_FONT_BYTES
            || !matches!(
                &data[..4],
                b"\0\x01\0\0" | b"OTTO" | b"true" | b"wOFF" | b"wOF2"
            )
        {
            return Err(Error::Input(
                "Выберите корректный шрифт TTF, OTF, WOFF или WOFF2 объёмом до 12 МБ.".into(),
            ));
        }
        let mut connection = self.connect()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = transaction
            .query_row(
                "SELECT id, name FROM fonts WHERE data = ?1 LIMIT 1",
                [data],
                |row| {
                    Ok(FontInfo {
                        id: row.get(0)?,
                        name: row.get(1)?,
                    })
                },
            )
            .optional()?;
        let font = if let Some(font) = existing {
            font
        } else {
            let font = FontInfo {
                id: Uuid::new_v4().to_string(),
                name,
            };
            transaction.execute(
                "INSERT INTO fonts VALUES (?1, ?2, ?3)",
                params![font.id, font.name, data],
            )?;
            font
        };
        transaction.commit()?;
        Ok(font)
    }

    pub fn data(&self, id: &str) -> Result<Vec<u8>> {
        self.connect()?
            .query_row("SELECT data FROM fonts WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?
            .ok_or_else(|| Error::Input("Шрифт больше не доступен в библиотеке.".into()))
    }
}
