use super::*;
use serde_json::{json, Value};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use writer_archive_core::library::{ComicPage, Region};

const MAX_PAGES: usize = 64;
const MAX_TOTAL_BYTES: u64 = 96 * 1024 * 1024;
const MAX_PAGE_BYTES: u64 = 24 * 1024 * 1024;
const MAX_REGIONS: usize = 200;

fn project(a: &Value) -> R<&str> {
    arg(a, "projectId")
}

pub(super) fn tools() -> Vec<Tool> {
    vec![
        tool(
            "manuscript_export",
            "Экспортирует документ рукописи в папку обмена проекта в одном из поддерживаемых форматов (docx, fb2, epub, md, txt). Существующий файл не перезаписывается.",
            1,
            json!({
                "projectId":{"type":"string"},
                "documentId":{"type":"string"},
                "file":{"type":"string"}
            }),
            &["projectId", "documentId", "file"],
        ),
        tool(
            "comic_import",
            "Импортирует комикс из страниц с изображениями и разметкой кадров (без OCR). Файлы берутся из папки обмена проекта.",
            1,
            json!({
                "projectId":{"type":"string"},
                "title":{"type":"string"},
                "pages":{
                    "type":"array",
                    "items":{
                        "type":"object",
                        "properties":{
                            "file":{"type":"string"},
                            "regions":{
                                "type":"array",
                                "items":{
                                    "type":"object",
                                    "properties":{
                                        "rect":{
                                            "type":"array",
                                            "items":{"type":"integer"},
                                            "minItems":4,
                                            "maxItems":4
                                        },
                                        "text":{"type":"string"}
                                    },
                                    "required":["rect", "text"]
                                }
                            }
                        },
                        "required":["file", "regions"]
                    }
                }
            }),
            &["projectId", "title", "pages"],
        ),
    ]
}

pub(super) fn call(ctx: &Context, name: &str, a: &Value) -> R<Value> {
    match name {
        "manuscript_export" => manuscript_export(ctx, a),
        "comic_import" => comic_import(ctx, a),
        _ => Err("Инструмент не поддерживается.".into()),
    }
}

fn manuscript_export(ctx: &Context, a: &Value) -> R<Value> {
    if ctx.files.is_none() {
        return Err("Папка обмена проекта недоступна.".into());
    }
    let pid = project(a)?;
    let docid = arg(a, "documentId")?;
    let file = arg(a, "file")?;

    let extension = Path::new(file)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .ok_or("Укажите файл с расширением формата экспорта.")?;
    if !crate::manuscript_export::FORMATS.contains(&extension.as_str()) {
        return Err("Формат экспорта не поддерживается.".into());
    }

    let doc = ctx.archive.writing_document(pid, docid)?;
    let target = io_path(ctx, file, true)?;
    let parent = target
        .parent()
        .ok_or("Не удалось определить папку вывода.")?;
    let temp = tempfile::tempdir_in(parent)?;
    let out = temp.path().join(format!("manuscript.{}", extension));
    crate::manuscript_export::save(&out, &extension, &doc)?;
    std::fs::hard_link(&out, &target)?;

    Ok(json!({"file":file,"revision":doc.info.revision}))
}

fn comic_import(ctx: &Context, a: &Value) -> R<Value> {
    if ctx.files.is_none() {
        return Err("Папка обмена проекта недоступна.".into());
    }
    let pid = project(a)?;
    let title = arg(a, "title")?;
    let pages_value = a
        .get("pages")
        .and_then(Value::as_array)
        .ok_or("Поле pages должно быть массивом.")?;
    if pages_value.is_empty() || pages_value.len() > MAX_PAGES {
        return Err("Количество страниц должно быть от 1 до 64.".into());
    }

    let mut total: u64 = 0;
    let mut pages: Vec<ComicPage> = Vec::with_capacity(pages_value.len());
    for page_value in pages_value {
        let file = page_value
            .get("file")
            .and_then(Value::as_str)
            .ok_or("У каждой страницы должен быть file.")?;
        let regions_value = page_value
            .get("regions")
            .and_then(Value::as_array)
            .ok_or("У каждой страницы должен быть массив regions.")?;
        if regions_value.is_empty() || regions_value.len() > MAX_REGIONS {
            return Err("Количество кадров страницы должно быть от 1 до 200.".into());
        }

        let mut regions: Vec<Region> = Vec::with_capacity(regions_value.len());
        for region_value in regions_value {
            let region: Region = serde_json::from_value(region_value.clone())
                .map_err(|_| "Некорректная разметка кадра.")?;
            let [x, y, a_val, b_val] = region.rect;
            if !(x < a_val && y < b_val && a_val <= 1000 && b_val <= 1000) {
                return Err("Некорректный прямоугольник кадра.".into());
            }
            if region.text.trim().is_empty() {
                return Err("Пустое описание кадра.".into());
            }
            regions.push(region);
        }

        let path = io_path(ctx, file, false)?;
        let image_file = File::open(path)?;
        let mut image = Vec::new();
        image_file
            .take(MAX_PAGE_BYTES + 1)
            .read_to_end(&mut image)?;
        if image.len() as u64 > MAX_PAGE_BYTES {
            return Err("Размер страницы превышает 24 МиБ.".into());
        }
        total = total
            .checked_add(image.len() as u64)
            .ok_or("Размер импорта слишком велик.")?;
        if total > MAX_TOTAL_BYTES {
            return Err("Суммарный размер страниц превышает 96 МиБ.".into());
        }
        crate::card_media::decode(&image, 6000)?;
        pages.push(ComicPage { image, regions });
    }

    let id = ctx.archive.import_comic(pid, title.to_string(), &pages)?;
    Ok(json!({"sourceId":id}))
}
