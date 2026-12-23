use super::*;
use writer_archive_core::writing::{DocumentContent, DocumentInfo, DocumentKind};

const MAX_CHARS_PER_CALL: usize = 50_000;

fn doc_info(info: &DocumentInfo) -> Value {
    json!({
        "id": info.id,
        "title": info.title,
        "folder": info.folder,
        "kind": match info.kind { DocumentKind::Manuscript => "manuscript", DocumentKind::Note => "note" },
        "author": info.author,
        "language": info.language,
        "archived": info.archived,
        "revision": info.revision,
        "updatedAt": info.updated_at
    })
}

fn required_project<'a>(_: &Context, a: &'a Value) -> R<&'a str> {
    arg(a, "projectId")
}
fn int_arg(a: &Value, k: &str) -> R<Option<i64>> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("Поле {k} должно быть целым числом.").into()),
    }
}

fn revision_arg(a: &Value) -> R<i64> {
    int_arg(a, "revision")?.ok_or_else(|| "Не указан revision документа.".into())
}

fn document_id<'a>(a: &'a Value) -> R<&'a str> {
    arg(a, "documentId")
}

fn kind_arg(a: &Value) -> R<Option<DocumentKind>> {
    match opt(a, "kind") {
        None | Some("") => Ok(None),
        Some("manuscript") => Ok(Some(DocumentKind::Manuscript)),
        Some("note") => Ok(Some(DocumentKind::Note)),
        Some(_) => Err("kind должен быть manuscript или note.".into()),
    }
}

fn has(a: &Value, k: &str) -> bool {
    matches!(a.get(k), Some(value) if !value.is_null())
}

fn char_offset(a: &Value) -> R<usize> {
    let offset = int_arg(a, "offset")?.unwrap_or(0);
    if offset < 0 {
        return Err("offset не может быть отрицательным.".into());
    }
    usize::try_from(offset).map_err(|_| "offset слишком велик.".into())
}

fn char_slice(body: &str, offset: usize, limit: Option<i64>) -> (String, usize) {
    let total = body.chars().count();
    let start = offset.min(total);
    let count = match limit {
        Some(limit) if limit < 0 => 0,
        Some(limit) => (limit as usize).min(MAX_CHARS_PER_CALL),
        None => MAX_CHARS_PER_CALL,
    };
    let text = body.chars().skip(start).take(count).collect::<String>();
    (text, total)
}

pub(super) fn tools() -> Vec<Tool> {
    vec![
        tool(
            "manuscripts_list",
            "Список рукописей и заметок проекта с поиском по тексту.",
            0,
            json!({
                "projectId": {"type": "string"},
                "query": {"type": "string"},
                "offset": {"type": "integer"},
                "limit": {"type": "integer"}
            }),
            &["projectId"],
        ),
        tool(
            "manuscript_get",
            "Получить метаданные и фрагмент текста рукописи или заметки по символьному смещению.",
            0,
            json!({
                "projectId": {"type": "string"},
                "documentId": {"type": "string"},
                "offset": {"type": "integer"},
                "limit": {"type": "integer"}
            }),
            &["projectId", "documentId"],
        ),
        tool(
            "manuscript_create",
            "Создать новую рукопись или заметку.",
            1,
            json!({
                "projectId": {"type": "string"},
                "title": {"type": "string"},
                "kind": {"type": "string", "enum": ["manuscript", "note"]},
                "folder": {"type": "string"},
                "language": {"type": "string"},
                "author": {"type": "string"},
                "body": {"type": "string"}
            }),
            &["projectId", "title"],
        ),
        tool(
            "manuscript_update",
            "Изменить заданные поля документа по revision; body или appendText взаимоисключающие.",
            1,
            json!({
                "projectId": {"type": "string"},
                "documentId": {"type": "string"},
                "revision": {"type": "integer"},
                "title": {"type": "string"},
                "folder": {"type": "string"},
                "language": {"type": "string"},
                "author": {"type": "string"},
                "kind": {"type": "string", "enum": ["manuscript", "note"]},
                "body": {"type": "string"},
                "appendText": {"type": "string"}
            }),
            &["projectId", "documentId", "revision"],
        ),
        tool(
            "manuscript_archive",
            "Архивировать или вернуть из архива документ по revision.",
            1,
            json!({
                "projectId": {"type": "string"},
                "documentId": {"type": "string"},
                "revision": {"type": "integer"},
                "archived": {"type": "boolean"}
            }),
            &["projectId", "documentId", "revision", "archived"],
        ),
        tool(
            "manuscript_delete",
            "Удалить документ по revision. Операция необратима.",
            2,
            json!({
                "projectId": {"type": "string"},
                "documentId": {"type": "string"},
                "revision": {"type": "integer"}
            }),
            &["projectId", "documentId", "revision"],
        ),
    ]
}

pub(super) fn call(ctx: &Context, name: &str, a: &Value) -> R<Value> {
    match name {
        "manuscripts_list" => {
            let project = required_project(ctx, a)?;
            let query = opt(a, "query").unwrap_or("");
            let documents = ctx.archive.writing_documents(project, query)?;
            let items = documents.iter().map(doc_info).collect::<Vec<_>>();
            Ok(page(items, a))
        }
        "manuscript_get" => {
            let project = required_project(ctx, a)?;
            let id = document_id(a)?;
            let offset = char_offset(a)?;
            let limit = int_arg(a, "limit")?;
            let document = ctx.archive.writing_document(project, id)?;
            let (body, total_chars) = char_slice(&document.body, offset, limit);
            Ok(json!({
                "metadata": doc_info(&document.info),
                "body": body,
                "totalChars": total_chars,
                "offset": offset
            }))
        }
        "manuscript_create" => {
            let project = required_project(ctx, a)?;
            let title = arg(a, "title")?;
            let mut content = DocumentContent::default();
            content.title = title.to_owned();
            if let Some(kind) = kind_arg(a)? {
                content.kind = kind;
            }
            if let Some(folder) = opt(a, "folder") {
                content.folder = folder.to_owned();
            }
            if let Some(language) = opt(a, "language") {
                content.language = language.to_owned();
            }
            if let Some(author) = opt(a, "author") {
                content.author = author.to_owned();
            }
            if let Some(body) = opt(a, "body") {
                content.body = body.to_owned();
            }
            let saved = ctx.archive.create_writing_document(project, content)?;
            Ok(doc_info(&saved.info))
        }
        "manuscript_update" => {
            let project = required_project(ctx, a)?;
            let id = document_id(a)?;
            let revision = revision_arg(a)?;
            if has(a, "body") && has(a, "appendText") {
                return Err("Поля body и appendText взаимоисключающие.".into());
            }
            let current = ctx.archive.writing_document(project, id)?;
            let mut content = current.content();
            if let Some(title) = opt(a, "title") {
                content.title = title.to_owned();
            }
            if let Some(folder) = opt(a, "folder") {
                content.folder = folder.to_owned();
            }
            if let Some(language) = opt(a, "language") {
                content.language = language.to_owned();
            }
            if let Some(author) = opt(a, "author") {
                content.author = author.to_owned();
            }
            if let Some(kind) = kind_arg(a)? {
                content.kind = kind;
            }
            if let Some(body) = opt(a, "body") {
                content.body = body.to_owned();
            }
            if let Some(append) = opt(a, "appendText") {
                content.body.push_str(append);
            }
            let saved = ctx
                .archive
                .update_writing_document(project, id, revision, content)?;
            Ok(doc_info(&saved.info))
        }
        "manuscript_archive" => {
            let project = required_project(ctx, a)?;
            let id = document_id(a)?;
            let revision = revision_arg(a)?;
            let archived = match a.get("archived") {
                Some(Value::Bool(value)) => *value,
                _ => return Err("Поле archived должно быть логическим значением.".into()),
            };
            let saved = ctx
                .archive
                .archive_writing_document(project, id, revision, archived)?;
            Ok(doc_info(&saved.info))
        }
        "manuscript_delete" => {
            let project = required_project(ctx, a)?;
            let id = document_id(a)?;
            let revision = revision_arg(a)?;
            ctx.archive.delete_writing_document(project, id, revision)?;
            Ok(json!({"documentId": id, "deleted": true}))
        }
        _ => Err(format!("Неизвестный инструмент: {name}").into()),
    }
}
