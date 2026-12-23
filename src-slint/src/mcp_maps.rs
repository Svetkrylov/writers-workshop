use super::*;
use image::ImageReader;
use serde_json::{json, Value};
use std::io::Cursor;
use writer_archive_core::maps::{check_image_size, MapInfo, MapMarker, MAX_MAP_BYTES};

fn project(a: &Value) -> R<&str> {
    arg(a, "projectId")
}

fn map_json(m: &MapInfo) -> Value {
    json!({"id":m.id,"title":m.title,"format":m.format,"width":m.width,"height":m.height,"archived":m.archived})
}

fn marker_json(m: &MapMarker) -> Value {
    json!({"id":m.id,"recordId":m.record_id,"x":m.x,"y":m.y,"label":m.label,"note":m.note})
}

pub(super) fn tools() -> Vec<Tool> {
    vec![
        tool(
            "maps_list",
            "Возвращает список карт проекта, включая архивные.",
            0,
            json!({"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":150},"projectId":{"type":"string"}}),
            &["projectId"],
        ),
        tool(
            "map_import",
            "Импортирует карту из PNG, JPEG или WebP в папке обмена проекта.",
            1,
            json!({
                "projectId":{"type":"string"},
                "title":{"type":"string"},
                "file":{"type":"string"}
            }),
            &["projectId", "title", "file"],
        ),
        tool(
            "map_update",
            "Меняет название карты и её признак архивирования.",
            1,
            json!({
                "projectId":{"type":"string"},
                "mapId":{"type":"string"},
                "title":{"type":"string"},
                "archived":{"type":"boolean"}
            }),
            &["projectId", "mapId", "title", "archived"],
        ),
        tool(
            "map_delete",
            "Удаляет карту со всеми метками.",
            2,
            json!({
                "projectId":{"type":"string"},
                "mapId":{"type":"string"}
            }),
            &["projectId", "mapId"],
        ),
        tool(
            "markers_list",
            "Возвращает метки карты с привязкой к карточкам каталога.",
            0,
            json!({"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":150},
                "projectId":{"type":"string"},
                "mapId":{"type":"string"}
            }),
            &["projectId", "mapId"],
        ),
        tool(
            "marker_save",
            "Создаёт или обновляет метку на карте.",
            1,
            json!({
                "projectId":{"type":"string"},
                "mapId":{"type":"string"},
                "recordId":{"type":"string"},
                "markerId":{"type":"string"},
                "x":{"type":"number"},
                "y":{"type":"number"},
                "label":{"type":"string"},
                "note":{"type":"string"}
            }),
            &["projectId", "mapId", "recordId", "x", "y"],
        ),
        tool(
            "marker_delete",
            "Удаляет метку с карты.",
            2,
            json!({
                "projectId":{"type":"string"},
                "mapId":{"type":"string"},
                "markerId":{"type":"string"}
            }),
            &["projectId", "mapId", "markerId"],
        ),
    ]
}

pub(super) fn call(ctx: &Context, name: &str, a: &Value) -> R<Value> {
    match name {
        "maps_list" => {
            let list = ctx.archive.maps(project(a)?)?;
            let items: Vec<Value> = list.iter().map(map_json).collect();
            Ok(page(items, a))
        }
        "map_import" => {
            let p = project(a)?;
            let title = arg(a, "title")?;
            let file = arg(a, "file")?;
            let path = io_path(ctx, file, false)?;
            use std::io::Read;
            let mut bytes = Vec::new();
            std::fs::File::open(&path)?
                .take(MAX_MAP_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
            if bytes.is_empty() || bytes.len() > MAX_MAP_BYTES {
                return Err("Файл карты пуст или больше 48 МиБ.".into());
            }
            let reader = ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?;
            let format = match reader.format() {
                Some(image::ImageFormat::Png) => "png",
                Some(image::ImageFormat::Jpeg) => "jpeg",
                Some(image::ImageFormat::WebP) => "webp",
                _ => return Err("Поддерживаются только PNG, JPEG и WebP.".into()),
            };
            let (width, height) = reader.into_dimensions()?;
            check_image_size(width, height)?;
            let id = ctx
                .archive
                .add_map(p, title, format, width, height, &bytes)?;
            let info = ctx.archive.map(p, &id)?.info;
            Ok(json!({"map": map_json(&info)}))
        }
        "map_update" => {
            let p = project(a)?;
            let map_id = arg(a, "mapId")?;
            let title = arg(a, "title")?;
            let archived = a
                .get("archived")
                .and_then(Value::as_bool)
                .ok_or("Поле archived должно быть логическим.")?;
            ctx.archive.update_map(p, map_id, title, archived)?;
            let info = ctx.archive.map(p, map_id)?.info;
            Ok(json!({"map": map_json(&info)}))
        }
        "map_delete" => {
            let p = project(a)?;
            let map_id = arg(a, "mapId")?;
            ctx.archive.remove_map(p, map_id)?;
            Ok(json!({"deleted": map_id}))
        }
        "markers_list" => {
            let p = project(a)?;
            let map_id = arg(a, "mapId")?;
            let list = ctx.archive.map_markers(p, map_id)?;
            let items: Vec<Value> = list.iter().map(marker_json).collect();
            Ok(page(items, a))
        }
        "marker_save" => {
            let p = project(a)?;
            let map_id = arg(a, "mapId")?;
            let record_id = arg(a, "recordId")?;
            let marker_id = opt(a, "markerId").unwrap_or("").to_owned();
            let x = number(a, "x")?;
            let y = number(a, "y")?;
            let label = opt(a, "label").unwrap_or("").to_owned();
            let note = opt(a, "note").unwrap_or("").to_owned();
            let marker = MapMarker {
                id: marker_id,
                record_id: record_id.to_owned(),
                x,
                y,
                label,
                note,
            };
            let saved = ctx.archive.save_map_marker(p, map_id, marker)?;
            Ok(json!({"marker": marker_json(&saved)}))
        }
        "marker_delete" => {
            let p = project(a)?;
            let map_id = arg(a, "mapId")?;
            let marker_id = arg(a, "markerId")?;
            ctx.archive.remove_map_marker(p, map_id, marker_id)?;
            Ok(json!({"deleted": marker_id}))
        }
        _ => Err(format!("Неизвестный инструмент: {name}").into()),
    }
}

fn number(a: &Value, k: &str) -> R<f64> {
    a.get(k)
        .and_then(Value::as_f64)
        .ok_or_else(|| format!("Поле {k} должно быть числом.").into())
}
