use super::*;
use base64::Engine as _;
use image::{DynamicImage, ImageFormat, ImageReader, Limits};
use serde_json::{json, Value};
use std::io::Cursor;
use writer_archive_core::storage::RecordImageEdit;

const MAX_SIDE: u32 = 1600;
const MAX_SOURCE_SIDE: u32 = 8192;
const MAX_SOURCE_PIXELS: u64 = 24_000_000;
const MAX_ALLOC: u64 = 144 * 1024 * 1024;
const MAX_INPUT_BYTES: usize = 48 * 1024 * 1024;

fn project(a: &Value) -> R<&str> {
    arg(a, "projectId")
}

fn record(a: &Value) -> R<&str> {
    arg(a, "recordId")
}

fn positive_i64(a: &Value, key: &str) -> R<i64> {
    match a.get(key) {
        Some(v) if v.as_i64().map(|n| n > 0).unwrap_or(false) => Ok(v.as_i64().unwrap()),
        _ => Err(format!("Параметр {key} должен быть положительным целым числом.").into()),
    }
}

fn positive_u32(a: &Value, key: &str) -> R<u32> {
    match a.get(key) {
        Some(v)
            if v.as_u64()
                .map(|n| n > 0 && n <= u64::from(u32::MAX))
                .unwrap_or(false) =>
        {
            Ok(v.as_u64().unwrap() as u32)
        }
        _ => Err(format!("Параметр {key} должен быть положительным целым числом.").into()),
    }
}

fn metadata_json(width: u32, height: u32) -> Value {
    json!({"width":width,"height":height})
}

fn image_payload(meta: Value, bytes: &[u8]) -> Value {
    json!({
        "meta": meta,
        "data": base64::engine::general_purpose::STANDARD.encode(bytes),
        "mimeType": "image/jpeg"
    })
}

fn decode_image(bytes: &[u8]) -> R<DynamicImage> {
    if bytes.is_empty() {
        return Err("Изображение пустое.".into());
    }
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("Изображение слишком большое для просмотра.".into());
    }

    let format = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("Не удалось определить формат изображения: {e}"))?
        .format()
        .ok_or_else(|| "Не удалось определить формат изображения.".to_string())?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP
    ) {
        return Err("Поддерживаются только PNG, JPEG и WebP.".into());
    }

    let (width, height) = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("Не удалось определить размеры изображения: {e}"))?
        .into_dimensions()
        .map_err(|e| format!("Не удалось прочитать размеры изображения: {e}"))?;
    if width == 0 || height == 0 {
        return Err("Изображение имеет недопустимые размеры.".into());
    }
    if width > MAX_SOURCE_SIDE || height > MAX_SOURCE_SIDE {
        return Err("Изображение слишком большое для просмотра.".into());
    }
    if u64::from(width).saturating_mul(u64::from(height)) > MAX_SOURCE_PIXELS {
        return Err("Изображение содержит слишком много пикселей.".into());
    }

    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("Не удалось открыть изображение: {e}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_SIDE);
    limits.max_image_height = Some(MAX_SOURCE_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|e| format!("Не удалось декодировать изображение: {e}").into())
}

fn to_jpeg_payload(bytes: &[u8]) -> R<Value> {
    let source = decode_image(bytes)?;
    let source_width = source.width();
    let source_height = source.height();

    let scaled = if source_width > MAX_SIDE || source_height > MAX_SIDE {
        source.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle)
    } else {
        source
    };
    let rgb = scaled.to_rgb8();

    let mut output = Vec::new();
    let mut cursor = Cursor::new(&mut output);
    DynamicImage::ImageRgb8(rgb)
        .write_to(&mut cursor, ImageFormat::Jpeg)
        .map_err(|e| format!("Не удалось подготовить JPEG: {e}"))?;

    Ok(image_payload(
        metadata_json(source_width, source_height),
        &output,
    ))
}

fn non_empty_image(bytes: Option<Vec<u8>>, not_found: &str) -> R<Vec<u8>> {
    match bytes {
        Some(bytes) if !bytes.is_empty() => Ok(bytes),
        _ => Err(not_found.into()),
    }
}

pub(super) fn tools() -> Vec<Tool> {
    vec![
        tool(
            "gallery_list",
            "Возвращает список идентификаторов изображений галереи записи без самих изображений.",
            0,
            json!({
                "projectId":{"type":"string","description":"Идентификатор проекта."},
                "recordId":{"type":"string","description":"Идентификатор записи."}
            }),
            &["projectId", "recordId"],
        ),
        tool(
            "gallery_view",
            "Возвращает изображение галереи записи в виде JPEG до 1600 пикселей по большей стороне.",
            0,
            json!({
                "projectId":{"type":"string","description":"Идентификатор проекта."},
                "recordId":{"type":"string","description":"Идентификатор записи."},
                "imageId":{"type":"integer","minimum":1,"description":"Положительный идентификатор изображения."}
            }),
            &["projectId", "recordId", "imageId"],
        ),
        tool(
            "gallery_add",
            "Добавляет изображение в галерею записи без удаления существующих изображений.",
            1,
            json!({
                "projectId":{"type":"string","description":"Идентификатор проекта."},
                "recordId":{"type":"string","description":"Идентификатор записи."},
                "expectedUpdatedAt":{"type":"string","description":"Ожидаемое значение updatedAt карточки для защиты от одновременного изменения."},
                "file":{"type":"string","description":"Путь к PNG, JPEG или WebP в папке обмена проекта."}
            }),
            &["projectId", "recordId", "expectedUpdatedAt", "file"],
        ),
        tool(
            "map_view",
            "Возвращает изображение карты в виде JPEG до 1600 пикселей по большей стороне.",
            0,
            json!({
                "projectId":{"type":"string","description":"Идентификатор проекта."},
                "mapId":{"type":"string","description":"Идентификатор карты."}
            }),
            &["projectId", "mapId"],
        ),
        tool(
            "comic_view",
            "Возвращает изображение параграфа комикса, прямоугольник области и текст в виде JPEG до 1600 пикселей по большей стороне.",
            0,
            json!({
                "projectId":{"type":"string","description":"Идентификатор проекта."},
                "sourceId":{"type":"string","description":"Идентификатор источника комикса."},
                "paragraph":{"type":"integer","minimum":1,"description":"Положительный номер параграфа."}
            }),
            &["projectId", "sourceId", "paragraph"],
        ),
    ]
}

pub(super) fn call(ctx: &Context, name: &str, a: &Value) -> R<Value> {
    let pid = project(a)?;
    match name {
        "gallery_list" => {
            let rid = record(a)?;
            let thumbnails = ctx.archive.record_thumbnails(pid, Some(rid))?;
            let ids: Vec<i64> = thumbnails.into_iter().map(|t| t.image_id).collect();
            Ok(json!({"imageIds": ids}))
        }
        "gallery_view" => {
            let rid = record(a)?;
            let image_id = positive_i64(a, "imageId")?;
            let bytes = non_empty_image(
                ctx.archive.record_image(pid, rid, image_id)?,
                "Изображение галереи не найдено.",
            )?;
            to_jpeg_payload(&bytes)
        }
        "gallery_add" => {
            let rid = record(a)?;
            let expected = arg(a, "expectedUpdatedAt")?;
            let path = io_path(ctx, arg(a, "file")?, false)?;
            let image = crate::card_media::read(&path)?;

            let world = ctx.archive.world(pid)?;
            let record = world
                .records
                .into_iter()
                .find(|r| r.id == rid)
                .ok_or_else(|| "Запись не найдена.".to_string())?;
            if record.updated_at != expected {
                return Err(
                    "Карточка была изменена другим действием. Обновите её и повторите добавление."
                        .into(),
                );
            }

            let record = ctx.archive.save_record_with_attachment(
                pid,
                record,
                None,
                RecordImageEdit {
                    remove: &[],
                    add: &[image],
                },
            )?;

            let thumbnails = ctx.archive.record_thumbnails(pid, Some(&record.id))?;
            let ids: Vec<i64> = thumbnails.into_iter().map(|t| t.image_id).collect();
            Ok(json!({"updatedAt": record.updated_at, "imageIds": ids}))
        }
        "map_view" => {
            let map_id = arg(a, "mapId")?;
            let map = ctx.archive.map(pid, map_id)?;
            let bytes = non_empty_image(Some(map.image), "Изображение карты не найдено.")?;
            to_jpeg_payload(&bytes)
        }
        "comic_view" => {
            let source_id = arg(a, "sourceId")?;
            let paragraph = positive_u32(a, "paragraph")?;
            let (bytes, region) = ctx
                .archive
                .comic_region(pid, source_id, paragraph)?
                .ok_or_else(|| "Параграф комикса не найден.".to_string())?;
            let bytes = non_empty_image(Some(bytes), "Изображение комикса не найдено.")?;
            let mut payload = to_jpeg_payload(&bytes)?;
            if let Some(meta) = payload.get_mut("meta") {
                if let Some(obj) = meta.as_object_mut() {
                    obj.insert("rect".to_string(), json!(region.rect));
                    obj.insert("textLines".to_string(), json!(region.text));
                }
            }
            Ok(payload)
        }
        _ => Err(format!("Неизвестный инструмент: {name}").into()),
    }
}
