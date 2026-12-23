use super::*;
use writer_archive_core::analysis;

const FORMAT_HINT: &str = "Верни JSON-объект ReviewedAnalysis. Поля records, relations, references, facts, tags — строго как в шаблоне. Для каждой из ссылок evidence.quote проверь, что цитата дословно (без правок, сокращений и перефразирования) содержится в тексте указанного абзаца source параграфа evidence.paragraph (нумерация абзацев с 1). Если цитата не найдена дословно — исправь цитату или номер абзаца, не выдумывай подтверждение. Поле evidence у записи — непустой список цитат; у facts claim.evidence — непустой список цитат; у relation/reference/tag evidence — один объект цитаты (не список). Не добавляй незаполненные поля и поля вне шаблона.";

pub(super) fn tools() -> Vec<Tool> {
    vec![
        tool(
            "analysis_format",
            "Возвращает JSON-шаблон входных параметров ReviewedAnalysis и русские инструкции для модели: как заполнять claims, evidence и references и как проверять дословность цитат и номера абзацев.",
            0,
            json!({
                "projectId": {"type": "string", "description": "Идентификатор проекта."}
            }),
            &["projectId"],
        ),
        tool(
            "analysis_stage",
            "Сохраняет предложенный ReviewedAnalysis как новый неприменённый черновик анализа источника.",
            1,
            json!({
                "projectId": {"type": "string"},
                "sourceId": {"type": "string"},
                "title": {"type": "string"},
                "packet": {"type": "object"}
            }),
            &["projectId", "sourceId", "title", "packet"],
        ),
        tool(
            "analysis_drafts",
            "Список черновиков анализа проекта.",
            0,
            json!({
                "projectId": {"type": "string"},
                "offset": {"type": "integer"},
                "limit": {"type": "integer"}
            }),
            &["projectId"],
        ),
        tool(
            "analysis_get",
            "Возвращает черновик анализа без целого текста источника: пакет, исключённые и сохранённые ключи.",
            0,
            json!({
                "projectId": {"type": "string"},
                "draftId": {"type": "string"}
            }),
            &["projectId", "draftId"],
        ),
        tool(
            "analysis_exclude",
            "Устанавливает список исключённых ключей предложений черновика анализа.",
            1,
            json!({
                "projectId": {"type": "string"},
                "draftId": {"type": "string"},
                "excluded": {"type": "array", "items": {"type": "string"}}
            }),
            &["projectId", "draftId", "excluded"],
        ),
        tool(
            "analysis_apply",
            "Применяет к проекту только явно указанные непустые выбранные ключи черновика; уже сохранённые, исключённые и отклонённые ключи запрещены.",
            1,
            json!({
                "projectId": {"type": "string"},
                "draftId": {"type": "string"},
                "keys": {"type": "array", "items": {"type": "string"}}
            }),
            &["projectId", "draftId", "keys"],
        ),
        tool(
            "analysis_delete",
            "Удаляет черновик анализа.",
            2,
            json!({
                "projectId": {"type": "string"},
                "draftId": {"type": "string"}
            }),
            &["projectId", "draftId"],
        ),
    ]
}

pub(super) fn call(ctx: &Context, name: &str, a: &Value) -> R<Value> {
    match name {
        "analysis_format" => {
            let project = arg(a, "projectId")?;
            let _ = ctx.archive.analysis_drafts(project)?;
            Ok(json!({
                "instructions": FORMAT_HINT,
                "template": {
                    "records": [{
                        "key": "rec-1",
                        "kind": "event",
                        "title": "Название записи",
                        "summary": "Краткое описание",
                        "subcategory": "категория",
                        "aliases": [],
                        "tags": [],
                        "properties": {},
                        "time_label": "",
                        "year": null,
                        "chapter": null,
                        "relative": null,
                        "evidence": [{"paragraph": 1, "quote": "дословная цитата из абзаца 1"}]
                    }],
                    "relations": [{
                        "period": null,
                        "from": "rec-1",
                        "to": "rec-2",
                        "label": "метка связи",
                        "directed": true,
                        "start": null,
                        "end": null,
                        "end_unknown": false,
                        "evidence": {"paragraph": 1, "quote": "дословная цитата"}
                    }],
                    "references": [{
                        "key": "rec-2",
                        "record_id": "UUID существующей записи",
                        "kind": "event",
                        "title": "Название упомянутой записи",
                        "evidence": {"paragraph": 1, "quote": "дословная цитата"}
                    }],
                    "facts": [{
                        "key": "fact-1",
                        "record_key": "rec-1",
                        "claim": {
                            "questions": [],
                            "period": null,
                            "field": "поле",
                            "value": "значение",
                            "status": "stated",
                            "attributed_to": null,
                            "time": null,
                            "evidence": [{"paragraph": 1, "quote": "дословная цитата"}]
                        }
                    }],
                    "tags": [{
                        "key": "tag-1",
                        "record_key": "rec-1",
                        "name": "метка",
                        "evidence": {"paragraph": 1, "quote": "дословная цитата"}
                    }]
                }
            }))
        }
        "analysis_stage" => {
            let project = arg(a, "projectId")?;
            let source_id = arg(a, "sourceId")?;
            let title = arg(a, "title")?;
            let packet_value = a.get("packet").ok_or("Не передан параметр packet.")?;
            let world = ctx.archive.world(project)?;
            let source = ctx.archive.source(project, source_id)?;
            let paragraphs: Vec<&str> = source
                .body
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if paragraphs.is_empty() {
                return Err("В тексте источника нет абзацев.".into());
            }
            let packet: analysis::ReviewedAnalysis = serde_json::from_value(packet_value.clone())?;
            if packet.records.is_empty()
                && packet.relations.is_empty()
                && packet.references.is_empty()
                && packet.facts.is_empty()
                && packet.tags.is_empty()
            {
                return Err("Анализ пуст: нет ни одного предложения.".into());
            }
            check_excerpts(&packet, &paragraphs)?;
            let mut draft = analysis::pipeline::AnalysisDraft::default();
            draft.packet = packet;
            draft.match_project(&world);
            let item = writer_archive_core::analysis_history::SavedDraft {
                id: uuid::Uuid::new_v4().to_string(),
                title: title.to_owned(),
                body: source.body.clone(),
                source_id: Some(source_id.to_owned()),
                draft,
                excluded: std::collections::HashSet::new(),
                saved: std::collections::HashSet::new(),
                resolved: std::collections::HashMap::new(),
            };
            ctx.archive.create_analysis_draft(project, &item)?;
            Ok(json!({"draftId": item.id}))
        }
        "analysis_drafts" => {
            let project = arg(a, "projectId")?;
            let rows = ctx.archive.analysis_drafts(project)?;
            let items: Vec<Value> = rows
                .into_iter()
                .map(|(id, title)| json!({"draftId": id, "title": title}))
                .collect();
            Ok(page(items, a))
        }
        "analysis_get" => {
            let project = arg(a, "projectId")?;
            let draft_id = arg(a, "draftId")?;
            let item = ctx.archive.analysis_draft(project, draft_id)?;
            let mut excluded: Vec<&String> = item.excluded.iter().collect();
            excluded.sort();
            let mut saved: Vec<&String> = item.saved.iter().collect();
            saved.sort();
            Ok(json!({
                "draftId": item.id,
                "title": item.title,
                "sourceId": item.source_id,
                "packet": serde_json::to_value(&item.draft.packet)?,
                "excluded": excluded,
                "saved": saved,
                "rejected": serde_json::to_value(&item.draft.rejected)?
            }))
        }
        "analysis_exclude" => {
            let project = arg(a, "projectId")?;
            let draft_id = arg(a, "draftId")?;
            let keys = string_list(a, "excluded")?;
            let _ = ctx.archive.analysis_draft(project, draft_id)?;
            ctx.archive
                .set_analysis_excluded(project, draft_id, &keys)?;
            Ok(json!({"draftId": draft_id, "excluded": keys.len()}))
        }
        "analysis_apply" => {
            let project = arg(a, "projectId")?;
            let draft_id = arg(a, "draftId")?;
            let keys = string_list(a, "keys")?;
            if keys.is_empty() {
                return Err("Не выбрано ни одного ключа для применения.".into());
            }
            let item = ctx.archive.analysis_draft(project, draft_id)?;
            if !item.saved.is_disjoint(&keys) {
                return Err("Один из ключей уже сохранён.".into());
            }
            if !item.excluded.is_disjoint(&keys) {
                return Err("Один из ключей исключён.".into());
            }
            if !item.draft.rejected.is_disjoint(&keys) {
                return Err("Один из ключей отклонён при перепроверке.".into());
            }
            let reviewed = item
                .draft
                .selected(&keys)
                .map_err(Box::<dyn std::error::Error>::from)?;
            let applied = ctx
                .archive
                .apply_analysis_draft(project, &item, reviewed, &keys)?;
            Ok(serde_json::to_value(applied)?)
        }
        "analysis_delete" => {
            let project = arg(a, "projectId")?;
            let draft_id = arg(a, "draftId")?;
            if ctx.level < 2 {
                return Err("Удаление черновиков требует уровня доступа 2.".into());
            }
            ctx.archive.delete_analysis_draft(project, draft_id)?;
            Ok(json!({"draftId": draft_id, "deleted": true}))
        }
        _ => Err("Неизвестный инструмент анализа.".into()),
    }
}

fn string_list(a: &Value, field: &str) -> R<std::collections::HashSet<String>> {
    let value = a.get(field).ok_or("Не передан обязательный список.")?;
    let items: Vec<String> = serde_json::from_value(value.clone())?;
    Ok(items.into_iter().collect())
}

fn check_excerpt(paragraph: u32, quote: &str, paragraphs: &[&str], context: &str) -> R<()> {
    let text = paragraphs
        .get(paragraph.saturating_sub(1) as usize)
        .ok_or("Ссылка на несуществующий абзац.")?;
    if quote.trim().is_empty() {
        return Err("Пустая цитата в evidence.".into());
    }
    if !text.contains(quote) {
        return Err(format!("Цитата не найдена дословно в абзаце {paragraph} ({context}).").into());
    }
    Ok(())
}

fn check_excerpts(packet: &analysis::ReviewedAnalysis, paragraphs: &[&str]) -> R<()> {
    for record in &packet.records {
        if record.evidence.is_empty() {
            return Err(format!("У записи {} нет подтверждающих цитат.", record.key).into());
        }
        for excerpt in &record.evidence {
            check_excerpt(excerpt.paragraph, &excerpt.quote, paragraphs, &record.key)?;
        }
    }
    for relation in &packet.relations {
        check_excerpt(
            relation.evidence.paragraph,
            &relation.evidence.quote,
            paragraphs,
            &relation.label,
        )?;
    }
    for reference in &packet.references {
        check_excerpt(
            reference.evidence.paragraph,
            &reference.evidence.quote,
            paragraphs,
            &reference.key,
        )?;
    }
    for tag in &packet.tags {
        check_excerpt(
            tag.evidence.paragraph,
            &tag.evidence.quote,
            paragraphs,
            &tag.key,
        )?;
    }
    for fact in &packet.facts {
        if fact.claim.evidence.is_empty() {
            return Err(format!("У факта {} нет подтверждающих цитат.", fact.key).into());
        }
        for excerpt in &fact.claim.evidence {
            check_excerpt(excerpt.paragraph, &excerpt.quote, paragraphs, &fact.key)?;
        }
    }
    Ok(())
}
