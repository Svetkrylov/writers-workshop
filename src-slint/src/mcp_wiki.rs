use super::*;
use crate::world::WikiCitation;
#[path = "mcp_wiki_update.rs"]
mod edit;
#[path = "mcp_append.rs"]
mod publish;
use writer_archive_core::analysis::article_synthesis::{
    ArticleProposal, ArticleSection, ArticleStatement, StatementKind,
};
use writer_archive_core::library::Cut;

fn wiki_context<'a>(
    ctx: &'a Context,
    a: &Value,
) -> R<(&'a Archive, writer_archive_core::model::World, String)> {
    let pid = arg(a, "projectId")?.to_string();
    let world = ctx.archive.world(&pid)?;
    Ok((&ctx.archive, world, pid))
}

pub(super) fn tools() -> Vec<Tool> {
    vec![
        tool(
            "wiki_get",
            "Динамическая статья энциклопедии по записи проекта. Срезы year/chapter фильтруют факты; без среза возвращается сохранённая авторская статья .wiki_article, если она есть.",
            0,
            json!({
                "projectId": {"type": "string"},
                "recordId": {"type": "string"},
                "year": {"type": "integer"},
                "chapter": {"type": "integer"},
                "includeUnknown": {"type": "boolean"}
            }),
            &["projectId", "recordId"],
        ),
        tool(
            "wiki_add",
            "Добавляет авторские разделы в статью проекта. Для полноценной статьи используйте заголовки Внешность, Характер и цели, Способности, Ограничения, Связи, Устройство мира, История или События. В чистом проекте сначала добавьте авторские заметки через source_add. Каждый абзац — прямое утверждение минимум с одной ссылкой на реальный абзац источника.",
            1,
            json!({
                "projectId": {"type": "string"},
                "recordId": {"type": "string"},
                "sections": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "heading": {"type": "string"},
                            "statements": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "text": {"type": "string"},
                                        "citations": {
                                            "type": "array",
                                            "items": {
                                                "type": "object",
                                                "properties": {
                                                    "sourceId": {"type": "string"},
                                                    "paragraph": {"type": "integer"}
                                                },
                                                "required": ["sourceId", "paragraph"]
                                            }
                                        }
                                    },
                                    "required": ["text", "citations"]
                                }
                            }
                        },
                        "required": ["heading", "statements"]
                    }
                }
            }),
            &["projectId", "recordId", "sections"],
        ),
        tool(
            "wiki_search",
            "Поиск по каталогу записей проекта. Возвращает id, title, kind, summary с постраничной выдачей.",
            0,
            json!({
                "projectId": {"type": "string"},
                "query": {"type": "string"},
                "offset": {"type": "integer"},
                "limit": {"type": "integer"}
            }),
            &["projectId"],
        ),
        edit::definition(),
    ]
}

pub(super) fn call(ctx: &Context, name: &str, a: &Value) -> R<Value> {
    match name {
        "wiki_get" => wiki_get(ctx, a),
        "wiki_add" => wiki_add(ctx, a),
        "wiki_search" => wiki_search(ctx, a),
        "wiki_update" => edit::update(ctx, a),
        other => Err(format!("Неизвестный инструмент: {other}").into()),
    }
}

fn wiki_get(ctx: &Context, a: &Value) -> R<Value> {
    let (archive, world, project_id) = wiki_context(ctx, a)?;
    let record_id = arg(a, "recordId")?;
    let record = world
        .records
        .iter()
        .find(|r| r.id == record_id)
        .ok_or_else(|| format!("Запись не найдена: {record_id}"))?;
    let year = match a.get("year") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            i32::try_from(
                v.as_i64()
                    .ok_or_else(|| "Поле year должно быть целым числом".to_string())?,
            )
            .map_err(|_| "Поле year вне диапазона i32".to_string())?,
        ),
    };
    let chapter = match a.get("chapter") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .ok_or_else(|| "Поле chapter должно быть неотрицательным целым".to_string())?
                as usize,
        ),
    };
    let include_unknown = a
        .get("includeUnknown")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let cut = Cut {
        year,
        chapter,
        include_unknown,
    };
    let atlas = archive.atlas(&world)?;
    let visible = atlas.project(&world, cut);
    let visible_record = visible
        .records
        .iter()
        .find(|r| r.id == record_id)
        .ok_or("Нет записи в срезе")?;
    let lines: Vec<Value> = atlas
        .article(&visible, visible_record, cut)
        .into_iter()
        .map(|line| {
            json!({
                "title": line.title,
                "text": line.text,
                "link": line.link,
                "src": line.src,
                "p": line.p,
                "issue": line.issue,
            })
        })
        .collect();
    if cut.active() {
        return Ok(json!({
            "recordId": record.id,
            "title": record.title,
            "kind": serde_json::to_value(&record.kind)?,
            "cut": {"year": year, "chapter": chapter, "includeUnknown": include_unknown},
            "lines": lines,
        }));
    }
    let stored = archive.wiki_article(&project_id, record_id)?;
    Ok(json!({
        "recordId": record.id,
        "title": record.title,
        "kind": serde_json::to_value(&record.kind)?,
        "cut": null,
        "lines": lines,
        "stored": stored,
    }))
}

fn wiki_add(ctx: &Context, a: &Value) -> R<Value> {
    let (archive, world, project_id) = wiki_context(ctx, a)?;
    let record_id = arg(a, "recordId")?.to_string();
    let record = world
        .records
        .iter()
        .find(|r| r.id == record_id)
        .ok_or_else(|| format!("Запись не найдена: {record_id}"))?
        .clone();
    let sections_value = a
        .get("sections")
        .cloned()
        .ok_or_else(|| "Поле sections обязательно".to_string())?;
    let raw_sections: Vec<Value> = serde_json::from_value(sections_value)?;
    if raw_sections.is_empty() {
        return Err("Список sections не должен быть пустым".into());
    }
    let mut counts: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    for src in &world.sources {
        counts.insert(src.id.clone(), src.paragraph_count);
    }
    let mut draft_sections: Vec<ArticleSection> = Vec::new();
    let mut citations: Vec<WikiCitation> = Vec::new();
    let mut citation_seq: u32 = 0;
    for raw in &raw_sections {
        let heading = raw
            .get("heading")
            .and_then(Value::as_str)
            .ok_or_else(|| "Каждый раздел должен содержать строку heading".to_string())?;
        if heading.trim().is_empty() {
            return Err("Заголовок раздела не должен быть пустым".into());
        }
        let stmts_raw = raw
            .get("statements")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("Раздел {heading} должен содержать массив statements"))?;
        if stmts_raw.is_empty() {
            return Err(format!("Раздел {heading} не содержит утверждений").into());
        }
        let mut statements: Vec<ArticleStatement> = Vec::new();
        for sraw in stmts_raw {
            let text = sraw
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "Утверждение должно содержать строку text".to_string())?;
            if text.trim().is_empty() {
                return Err("Текст утверждения не должен быть пустым".into());
            }
            let cits = sraw
                .get("citations")
                .and_then(Value::as_array)
                .ok_or_else(|| "Утверждение должно содержать массив citations".to_string())?;
            if cits.is_empty() {
                return Err("Утверждение должно содержать минимум одну ссылку".into());
            }
            let mut fact_ids: Vec<String> = Vec::new();
            for craw in cits {
                let source_id = craw
                    .get("sourceId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "Ссылка должна содержать строку sourceId".to_string())?;
                if source_id.trim().is_empty() {
                    return Err("Поле sourceId в ссылке не должно быть пустым".into());
                }
                let paragraph = craw
                    .get("paragraph")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| "Ссылка должна содержать целое число paragraph".to_string())?;
                if paragraph < 1 {
                    return Err(format!("Абзац должен быть 1-based: {paragraph}").into());
                }
                let paragraph_u = u32::try_from(paragraph)
                    .map_err(|_| format!("Абзац вне диапазона u32: {paragraph}"))?;
                let total = counts
                    .get(source_id)
                    .copied()
                    .ok_or_else(|| format!("Источник не найден в проекте: {source_id}"))?;
                if paragraph_u > total {
                    return Err(format!(
                        "Абзац {paragraph_u} вне диапазона источника {source_id} (максимум {total})"
                    )
                    .into());
                }
                citation_seq += 1;
                let id = format!("c{citation_seq}");
                citations.push((id.clone(), source_id.to_string(), paragraph_u));
                fact_ids.push(id);
            }
            statements.push(ArticleStatement {
                text: text.to_string(),
                kind: StatementKind::Direct,
                cited_fact_ids: fact_ids,
            });
        }
        draft_sections.push(ArticleSection {
            heading: heading.to_string(),
            statements,
        });
    }
    let proposal = ArticleProposal {
        record_id: record_id.clone(),
        title: record.title.clone(),
        sections: draft_sections,
    };
    let saved = publish::append(archive, &project_id, &record_id, proposal, citations)?;
    Ok(json!({
        "projectId": project_id,
        "recordId": record_id,
        "proposal": serde_json::to_value(&saved)?,
    }))
}

fn wiki_search(ctx: &Context, a: &Value) -> R<Value> {
    let (_archive, world, _project_id) = wiki_context(ctx, a)?;
    let query = opt(a, "query").unwrap_or("");
    let hits = writer_archive_core::library::search(&world, query);
    let mut list: Vec<Value> = Vec::with_capacity(hits.len());
    for rec in hits {
        list.push(json!({
            "id": rec.id,
            "title": rec.title,
            "kind": serde_json::to_value(&rec.kind)?,
            "summary": rec.summary,
        }));
    }
    Ok(page(list, a))
}
