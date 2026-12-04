use crate::storage::{invalid, Archive, Result};
use rusqlite::{params, OptionalExtension, Row};
use uuid::Uuid;

pub const MAX_MAP_BYTES: usize = 48 * 1024 * 1024;
pub const MAX_MAP_SIDE: u32 = 8192;
pub const MAX_MAP_PIXELS: u64 = 20_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapInfo {
    pub id: String,
    pub title: String,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub archived: bool,
}

pub struct WorldMap {
    pub info: MapInfo,
    pub image: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MapMarker {
    pub id: String,
    pub record_id: String,
    pub x: f64,
    pub y: f64,
    pub label: String,
    pub note: String,
}

fn map_info(row: &Row<'_>) -> rusqlite::Result<MapInfo> {
    Ok(MapInfo {
        id: row.get(0)?,
        title: row.get(1)?,
        format: row.get(2)?,
        width: row.get(3)?,
        height: row.get(4)?,
        archived: row.get(5)?,
    })
}

fn map_title(title: &str) -> Result<&str> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 150 {
        return Err(invalid("Введите название карты до 150 символов."));
    }
    Ok(title)
}

fn map_marker(row: &Row<'_>) -> rusqlite::Result<MapMarker> {
    Ok(MapMarker {
        id: row.get(0)?,
        record_id: row.get(1)?,
        x: row.get(2)?,
        y: row.get(3)?,
        label: row.get(4)?,
        note: row.get(5)?,
    })
}

pub fn check_image_size(width: u32, height: u32) -> Result<()> {
    if width == 0
        || height == 0
        || width.max(height) > MAX_MAP_SIDE
        || u64::from(width) * u64::from(height) > MAX_MAP_PIXELS
    {
        return Err(invalid(
            "Карта должна быть до 8192 пикселей по стороне и до 20 мегапикселей.",
        ));
    }
    Ok(())
}

impl Archive {
    pub fn maps(&self, project: &str) -> Result<Vec<MapInfo>> {
        let db = self.connection(project)?;
        let mut query = db.prepare("SELECT id,title,image_format,width,height,archived FROM world_maps ORDER BY archived,updated_at DESC,id")?;
        let rows = query.query_map([], map_info)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn map(&self, project: &str, map: &str) -> Result<WorldMap> {
        let db = self.connection(project)?;
        db.query_row("SELECT id,title,image_format,width,height,archived,image_data FROM world_maps WHERE id=?1", [map], |row| {
            Ok(WorldMap { info: map_info(row)?, image: row.get(6)? })
        }).optional()?.ok_or_else(|| invalid("Карта не найдена."))
    }

    pub fn add_map(
        &self,
        project: &str,
        title: &str,
        format: &str,
        width: u32,
        height: u32,
        image: &[u8],
    ) -> Result<String> {
        let title = map_title(title)?;
        check_image_size(width, height)?;
        if image.is_empty()
            || image.len() > MAX_MAP_BYTES
            || !matches!(format, "png" | "jpeg" | "webp")
        {
            return Err(invalid("Выберите PNG, JPEG или WebP объёмом до 48 МиБ."));
        }
        let db = self.connection(project)?;
        let id = Uuid::new_v4().to_string();
        db.execute("INSERT INTO world_maps(id,title,image_format,width,height,image_data) VALUES(?1,?2,?3,?4,?5,?6)",
            params![id, title, format, width, height, image])?;
        Ok(id)
    }

    pub fn update_map(&self, project: &str, map: &str, title: &str, archived: bool) -> Result<()> {
        let title = map_title(title)?;
        let db = self.connection(project)?;
        if db.execute("UPDATE world_maps SET title=?1,archived=?2,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?3",
            params![title, archived, map])? != 1 {
            return Err(invalid("Карта не найдена."));
        }
        Ok(())
    }

    pub fn remove_map(&self, project: &str, map: &str) -> Result<()> {
        let db = self.connection(project)?;
        if db.execute("DELETE FROM world_maps WHERE id=?1", [map])? != 1 {
            return Err(invalid("Карта не найдена."));
        }
        Ok(())
    }

    pub fn map_markers(&self, project: &str, map: &str) -> Result<Vec<MapMarker>> {
        let db = self.connection(project)?;
        let mut query = db.prepare(
            "SELECT id,record_id,x,y,label,note FROM map_markers WHERE map_id=?1 ORDER BY rowid",
        )?;
        let rows = query.query_map([map], map_marker)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_map_marker(
        &self,
        project: &str,
        map: &str,
        mut marker: MapMarker,
    ) -> Result<MapMarker> {
        if !(0.0..=1.0).contains(&marker.x) || !(0.0..=1.0).contains(&marker.y) {
            return Err(invalid("Укажите точку в границах изображения."));
        }
        marker.label = marker.label.trim().to_owned();
        marker.note = marker.note.trim().to_owned();
        if marker.label.chars().count() > 150 || marker.note.chars().count() > 2000 {
            return Err(invalid(
                "Подпись метки должна быть до 150 символов, заметка — до 2000.",
            ));
        }
        let mut db = self.connection(project)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM world_maps WHERE id=?1 AND archived=0)",
            [map],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(invalid(
                "Восстановите карту из архива, чтобы изменить метки.",
            ));
        }
        if marker.id.is_empty() {
            if !tx.query_row("SELECT EXISTS(SELECT 1 FROM records WHERE id=?1 AND archived=0)", [&marker.record_id], |row| row.get::<_, bool>(0))? {
                return Err(invalid("Выберите доступную карточку проекта."));
            }
            marker.id = Uuid::new_v4().to_string();
            tx.execute("INSERT INTO map_markers(id,map_id,record_id,x,y,label,note) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![marker.id, map, marker.record_id, marker.x, marker.y, marker.label, marker.note])?;
        } else if tx.execute("UPDATE map_markers SET record_id=?1,x=?2,y=?3,label=?4,note=?5
            WHERE id=?6 AND map_id=?7 AND (record_id=?1 OR EXISTS(SELECT 1 FROM records WHERE id=?1 AND archived=0))",
            params![marker.record_id, marker.x, marker.y, marker.label, marker.note, marker.id, map])? != 1 {
            return Err(invalid("Метка или карточка проекта недоступна."));
        }
        tx.commit()?;
        Ok(marker)
    }

    pub fn remove_map_marker(&self, project: &str, map: &str, marker: &str) -> Result<()> {
        let db = self.connection(project)?;
        if db.execute("DELETE FROM map_markers WHERE id=?1 AND map_id=?2 AND EXISTS(SELECT 1 FROM world_maps WHERE id=?2 AND archived=0)", params![marker, map])? != 1 {
            return Err(invalid("Метка не найдена или карта в архиве."));
        }
        Ok(())
    }
}
