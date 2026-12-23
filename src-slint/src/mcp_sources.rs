use super::*;

const MAX_BOOK_BYTES: usize = 64 * 1024 * 1024;

fn paragraph_list(body: &str) -> Vec<&str> {
    body.split('\n')
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

fn book_format(file: &str) -> Option<&'static str> {
    let lower = file.to_ascii_lowercase();
    if lower.ends_with(".epub") {
        Some("epub")
    } else if lower.ends_with(".fb2.zip") {
        Some("fb2-zip")
    } else if lower.ends_with(".fb2") {
        Some("fb2")
    } else {
        None
    }
}

pub(super) fn tools() -> Vec<Tool> {
    vec![
        tool(
            "sources_list",
            "Показывает источники выбранного проекта с постраничной выдачей.",
            0,
            json!({
                "projectId": {"type": "string"},
                "offset": {"type": "integer"},
                "limit": {"type": "integer"}
            }),
            &["projectId"],
        ),
        tool(
            "source_read",
            "Читает непустые абзацы источника с нумерацией с единицы и постраничной выдачей.",
            0,
            json!({
                "projectId": {"type": "string"},
                "sourceId": {"type": "string"},
                "offset": {"type": "integer"},
                "limit": {"type": "integer"},
                "query": {"type": "string"}
            }),
            &["projectId", "sourceId"],
        ),
        tool(
            "source_add",
            "Добавляет новый текстовый источник в проект.",
            1,
            json!({
                "projectId": {"type": "string"},
                "title": {"type": "string"},
                "body": {"type": "string"}
            }),
            &["projectId", "title", "body"],
        ),
        tool(
            "source_import",
            "Импортирует текст из файла txt, epub, fb2 или fb2.zip в выбранный проект.",
            1,
            json!({
                "projectId": {"type": "string"},
                "file": {"type": "string"},
                "title": {"type": "string"}
            }),
            &["projectId", "file"],
        ),
        tool(
            "project_export",
            "Сохраняет пакет проекта в новый файл .writerproj в папке обмена.",
            1,
            json!({
                "projectId": {"type": "string"},
                "file": {"type": "string"}
            }),
            &["projectId", "file"],
        ),
        tool(
            "project_import",
            "Импортирует проект из файла .writerproj из папки обмена.",
            1,
            json!({
                "file": {"type": "string"}
            }),
            &["file"],
        ),
    ]
}

pub(super) fn call(ctx: &Context, name: &str, a: &Value) -> R<Value> {
    match name {
        "sources_list" => {
            let project_id = arg(a, "projectId")?;
            let view = json!(ctx.archive.world(project_id)?);
            let list = view
                .get("sources")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            Ok(page(list, a))
        }
        "source_read" => {
            let (project_id, source_id) = (arg(a, "projectId")?, arg(a, "sourceId")?);
            let source = ctx.archive.source(project_id, source_id)?;
            let paragraphs = paragraph_list(&source.body);
            let query = opt(a, "query").filter(|q| !q.is_empty());
            let items: Vec<Value> = paragraphs
                .iter()
                .enumerate()
                .filter(|(_, text)| query.is_none_or(|q| text.contains(q)))
                .map(|(i, text)| json!({"paragraph": i + 1, "text": text}))
                .collect();
            Ok(page(items, a))
        }
        "source_add" => {
            let project_id = arg(a, "projectId")?;
            let title = arg(a, "title")?;
            let body = arg(a, "body")?;
            let info =
                ctx.archive
                    .import_source(project_id, title.to_string(), body.to_string())?;
            Ok(json!(info))
        }
        "source_import" => {
            let project_id = arg(a, "projectId")?;
            let file = arg(a, "file")?;
            let path = io_path(ctx, file, false)?;
            if book_format(file).is_none() && !file.to_ascii_lowercase().ends_with(".txt") {
                return Err("Нужен TXT, EPUB или FB2".into());
            }
            if path.metadata()?.len() > MAX_BOOK_BYTES as u64 {
                return Err("Размер книги превышает 64 МБ".into());
            }
            let data = std::fs::read(&path)?;
            if data.len() > MAX_BOOK_BYTES {
                return Err("Выберите книгу объёмом не более 64 МБ.".into());
            }
            let book = if let Some(format) = book_format(file) {
                writer_archive_core::ebooks::parse(format, &data)?
            } else {
                if data.len() > MAX_BOOK_BYTES {
                    return Err("Выберите книгу объёмом не более 64 МБ.".into());
                }
                let body =
                    String::from_utf8(data).map_err(|_| "Файл должен быть в кодировке UTF-8.")?;
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(file)
                    .to_string();
                writer_archive_core::ebooks::BookText { title: stem, body }
            };
            let title = opt(a, "title")
                .filter(|t| !t.is_empty())
                .unwrap_or(&book.title);
            let info =
                ctx.archive
                    .import_source(project_id, title.trim().to_string(), book.body)?;
            Ok(json!(info))
        }
        "project_export" => {
            let project_id = arg(a, "projectId")?;
            let file = arg(a, "file")?;
            if !file.to_ascii_lowercase().ends_with(".writerproj") {
                return Err("Требуется расширение .writerproj".into());
            }
            let target = io_path(ctx, file, true)?;
            if target.try_exists()? {
                return Err("Такой файл уже существует. Укажите другое имя.".into());
            }
            let view = Value::Null;
            let dir = target
                .parent()
                .ok_or_else(|| Box::<dyn std::error::Error>::from("Папка экспорта недоступна."))?;
            let tempdir = tempfile::tempdir_in(dir)?;
            let temp = tempdir.path().join("package.writerproj");
            ctx.archive.export_package(project_id, &temp, view)?;
            std::fs::hard_link(&temp, &target)?;
            Ok(json!({"file": file, "projectId": project_id}))
        }
        "project_import" => {
            let file = arg(a, "file")?;
            if !file.to_ascii_lowercase().ends_with(".writerproj") {
                return Err("Файл проекта должен иметь расширение .writerproj.".into());
            }
            let path = io_path(ctx, file, false)?;
            let imported = ctx.archive.import_project(&path)?;
            Ok(serde_json::to_value(imported.project)?)
        }
        _ => Err(format!("Неизвестный инструмент: {name}").into()),
    }
}
