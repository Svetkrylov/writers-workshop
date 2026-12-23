use super::*;
use std::collections::BTreeMap;
use writer_archive_core::model::Timing;
fn project_id(ctx: &Context, a: &Value) -> R<String> {
    let id = arg(a, "projectId")?;
    if ctx.project.as_deref().is_some_and(|p| p != id) {
        return Err("Доступ к другому проекту запрещён.".into());
    }
    Ok(id.to_string())
}

fn kind(s: &str) -> R<Kind> {
    serde_json::from_value(Value::String(s.to_string()))
        .map_err(|_| format!("Неизвестный вид записи: {s}").into())
}

fn ensure_version(record: &Record, expected: &str) -> R<()> {
    if record.updated_at != expected {
        return Err("Запись изменена другими: обновите данные и повторите.".into());
    }
    Ok(())
}

fn timing_patch(old: &Timing, v: &Value) -> R<Timing> {
    if !v.is_object() {
        return Err("timing должен быть объектом.".into());
    }
    let mut t = old.clone();
    let obj = v.as_object().unwrap();
    for (k, val) in obj {
        match k.as_str() {
            "year" => t.year = serde_json::from_value(val.clone())?,
            "endYear" => t.end_year = serde_json::from_value(val.clone())?,
            "approximate" => t.approximate = serde_json::from_value(val.clone())?,
            "label" => t.label = serde_json::from_value(val.clone())?,
            "chapter" => t.chapter = serde_json::from_value(val.clone())?,
            "anchorId" => t.anchor_id = serde_json::from_value(val.clone())?,
            "order" => t.order = serde_json::from_value(val.clone())?,
            other => return Err(format!("Неизвестное поле timing: {other}").into()),
        }
    }
    Ok(t)
}

fn record_patch(base: &Record, patch: &Value) -> R<Record> {
    if !patch.is_object() {
        return Err("record должен быть объектом.".into());
    }
    let mut r = base.clone();
    for (k, v) in patch.as_object().unwrap() {
        match k.as_str() {
            "title" => r.title = serde_json::from_value(v.clone())?,
            "summary" => r.summary = serde_json::from_value(v.clone())?,
            "kind" => r.kind = serde_json::from_value(v.clone())?,
            "tags" => r.tags = serde_json::from_value(v.clone())?,
            "aliases" => r.aliases = serde_json::from_value(v.clone())?,
            "customTypeId" => r.custom_type_id = serde_json::from_value(v.clone())?,
            "subcategoryId" => r.subcategory_id = serde_json::from_value(v.clone())?,
            "properties" => {
                r.properties = serde_json::from_value::<BTreeMap<String, String>>(v.clone())?
            }
            "timing" => r.timing = timing_patch(&r.timing, v)?,
            "sourceId" => r.source_id = serde_json::from_value(v.clone())?,
            "sourceParagraph" => r.source_paragraph = serde_json::from_value(v.clone())?,
            other => return Err(format!("Неизвестное поле record: {other}").into()),
        }
    }
    Ok(r)
}

fn new_record(ctx: &Context, pid: &str, patch: &Value) -> R<Record> {
    let base = Record {
        id: String::new(),
        kind: Kind::Character,
        custom_type_id: None,
        title: String::new(),
        summary: String::new(),
        aliases: Vec::new(),
        tags: Vec::new(),
        subcategory_id: None,
        properties: BTreeMap::new(),
        facts: Vec::new(),
        timing: Timing::default(),
        source_id: None,
        source_paragraph: None,
        archived: false,
        updated_at: String::new(),
    };
    let r = record_patch(&base, patch)?;
    if r.title.trim().is_empty() {
        return Err("Поле title обязательно.".into());
    }
    if !patch.get("kind").is_some() {
        return Err("Поле kind обязательно.".into());
    }
    if let Some(p) = patch.get("sourceParagraph").and_then(Value::as_u64) {
        if p == 0 {
            return Err("sourceParagraph должен быть положительным.".into());
        }
    }
    let _ = (ctx, pid);
    Ok(r)
}

fn summary_value(r: &Record) -> Value {
    let mut s: String = r.summary.chars().take(250).collect();
    if r.summary.chars().count() > 250 {
        s.push('…');
    }
    json!({
        "id": r.id,
        "title": r.title,
        "summary": s,
        "kind": r.kind,
        "tags": r.tags,
        "updatedAt": r.updated_at
    })
}

pub(super) fn tools() -> Vec<Tool> {
    use serde_json::json;
    let record_props = json!({
        "title":{"type":"string"},"kind":{"type":"string","enum":["character","organization","country","place","event","lore"]},
        "summary":{"type":"string"},"tags":{"type":"array","items":{"type":"string"}},"aliases":{"type":"array","items":{"type":"string"}},
        "customTypeId":{"type":["string","null"]},"subcategoryId":{"type":["string","null"]},
        "properties":{"type":"object","additionalProperties":{"type":"string"}},
        "timing":{"type":"object","additionalProperties":false,"properties":{
            "year":{"type":["integer","null"]},"endYear":{"type":["integer","null"]},
            "chapter":{"type":["integer","null"],"minimum":1},"approximate":{"type":"boolean"},
            "label":{"type":"string"},"anchorId":{"type":["string","null"]},
            "order":{"type":["string","null"],"enum":["before","after",null]}
        }},"sourceId":{"type":["string","null"]},"sourceParagraph":{"type":["integer","null"],"minimum":1}
    });
    vec![
        tool(
            "projects_list",
            "Список проектов архива.",
            0,
            json!({}),
            &[],
        ),
        tool(
            "project_create",
            "Создать проект.",
            1,
            json!({"name":{"type":"string"},"description":{"type":"string"}}),
            &["name"],
        ),
        tool(
            "project_info",
            "Сведения о проекте.",
            0,
            json!({"projectId":{"type":"string"}}),
            &["projectId"],
        ),
        tool(
            "records_list",
            "Поиск записей проекта.",
            0,
            json!({"projectId":{"type":"string"},"query":{"type":"string"},"kind":{"type":"string"},"tag":{"type":"string"},"archived":{"type":"boolean"},"offset":{"type":"integer"},"limit":{"type":"integer"}}),
            &["projectId"],
        ),
        tool(
            "record_get",
            "Получить запись.",
            0,
            json!({"projectId":{"type":"string"},"recordId":{"type":"string"}}),
            &["projectId", "recordId"],
        ),
        tool(
            "record_create",
            "Создать запись.",
            1,
            json!({"projectId":{"type":"string"},"record":{"type":"object","properties":record_props,"required":["title","kind"],"additionalProperties":false}}),
            &["projectId", "record"],
        ),
        tool(
            "record_update",
            "Обновить указанные поля записи. Передайте updatedAt из свежего record_get как expectedUpdatedAt. Массивы и properties заменяются целиком.",
            1,
            json!({"projectId":{"type":"string"},"recordId":{"type":"string"},"expectedUpdatedAt":{"type":"string"},"record":{"type":"object","properties":record_props,"additionalProperties":false}}),
            &["projectId", "recordId", "expectedUpdatedAt", "record"],
        ),
        tool(
            "record_archive",
            "Архивировать запись.",
            1,
            json!({"projectId":{"type":"string"},"recordId":{"type":"string"},"archived":{"type":"boolean"}}),
            &["projectId", "recordId", "archived"],
        ),
        tool(
            "tag_create",
            "Создать тег.",
            1,
            json!({"projectId":{"type":"string"},"name":{"type":"string"}}),
            &["projectId", "name"],
        ),
        tool(
            "subcategory_create",
            "Создать подкатегорию.",
            1,
            json!({"projectId":{"type":"string"},"kind":{"type":"string"},"name":{"type":"string"},"customTypeId":{"type":["string","null"]}}),
            &["projectId", "kind", "name"],
        ),
        tool(
            "record_type_create",
            "Создать тип записи.",
            1,
            json!({"projectId":{"type":"string"},"baseKind":{"type":"string"},"name":{"type":"string"}}),
            &["projectId", "baseKind", "name"],
        ),
    ]
}

pub(super) fn call(ctx: &Context, name: &str, a: &Value) -> R<Value> {
    match name {
        "projects_list" => {
            let mut list = ctx.archive.projects()?;
            if let Some(p) = &ctx.project {
                list.retain(|x| &x.id == p);
            }
            Ok(json!(list))
        }
        "project_create" => {
            if ctx.project.is_some() {
                return Err("Создание проекта запрещено в ограниченном режиме.".into());
            }
            let name = arg(a, "name")?;
            let desc = opt(a, "description").unwrap_or("");
            let p = ctx
                .archive
                .create(name.to_string(), desc.to_string(), false)?;
            Ok(json!(p))
        }
        "project_info" => {
            let pid = project_id(ctx, a)?;
            let world = ctx.archive.world(&pid)?;
            let records = world.records;
            let project = serde_json::to_value(&world.project)?;
            let custom = world.custom_record_types;
            let subs = world.subcategories;
            Ok(json!({
                "project": project,
                "recordCount": records.len(), "relationCount":world.relations.len(),
                "sources": world.sources,
                "tags": world.tags,
                "subcategories": subs,
                "customRecordTypes": custom
            }))
        }
        "records_list" => {
            let pid = project_id(ctx, a)?;
            let ids: Vec<String> = if let Some(q) = opt(a, "query") {
                if q.is_empty() {
                    Vec::new()
                } else {
                    ctx.archive.search(&pid, q)?
                }
            } else {
                Vec::new()
            };
            let all = if opt(a, "query").unwrap_or("").trim().is_empty() {
                ctx.archive.world(&pid)?.records
            } else {
                let w = ctx.archive.world(&pid)?;
                let set: std::collections::HashSet<_> = ids.iter().cloned().collect();
                w.records
                    .into_iter()
                    .filter(|r| set.contains(&r.id))
                    .collect()
            };
            let kind_f = opt(a, "kind").map(kind).transpose()?;
            let tag_f = opt(a, "tag");
            let archived = a.get("archived").and_then(Value::as_bool).unwrap_or(false);
            let mut items = Vec::new();
            for r in all {
                if r.archived != archived {
                    continue;
                }
                if kind_f.is_some_and(|k| r.kind != k) {
                    continue;
                }
                if let Some(t) = tag_f {
                    if !r.tags.iter().any(|x| x == t) {
                        continue;
                    }
                }
                items.push(summary_value(&r));
            }

            Ok(page(items, a))
        }
        "record_get" => {
            let pid = project_id(ctx, a)?;
            let id = arg(a, "recordId")?;
            let w = ctx.archive.world(&pid)?;
            let r = w
                .records
                .into_iter()
                .find(|r| r.id == id)
                .ok_or("Запись не найдена.")?;
            Ok(serde_json::to_value(r)?)
        }
        "record_create" => {
            let pid = project_id(ctx, a)?;
            let patch = a.get("record").ok_or("Поле record обязательно.")?;
            let r = new_record(ctx, &pid, patch)?;
            let saved = ctx.archive.save_record(&pid, r)?;
            Ok(serde_json::to_value(saved)?)
        }
        "record_update" => {
            let pid = project_id(ctx, a)?;
            let id = arg(a, "recordId")?;
            let expected = arg(a, "expectedUpdatedAt")?;
            let patch = a.get("record").ok_or("Поле record обязательно.")?;
            let w = ctx.archive.world(&pid)?;
            let old = w
                .records
                .into_iter()
                .find(|r| r.id == id)
                .ok_or("Запись не найдена.")?;
            ensure_version(&old, expected)?;
            let mut next = record_patch(&old, patch)?;
            next.updated_at = old.updated_at.clone();
            next.archived = old.archived;
            let saved = ctx.archive.save_record(&pid, next)?;
            Ok(serde_json::to_value(saved)?)
        }
        "record_archive" => {
            let pid = project_id(ctx, a)?;
            let id = arg(a, "recordId")?;
            let archived = a
                .get("archived")
                .and_then(Value::as_bool)
                .ok_or("Поле archived обязательно.")?;
            ctx.archive.set_archived(&pid, id, archived)?;
            Ok(json!({"ok": true}))
        }
        "tag_create" => {
            let pid = project_id(ctx, a)?;
            let n = arg(a, "name")?;
            Ok(json!({ "tag": ctx.archive.create_tag(&pid, n.to_string())? }))
        }
        "subcategory_create" => {
            let pid = project_id(ctx, a)?;
            let k = kind(arg(a, "kind")?)?;
            let n = arg(a, "name")?;
            let c = opt(a, "customTypeId");
            let s = ctx.archive.create_subcategory(&pid, k, c, n.to_string())?;
            Ok(serde_json::to_value(s)?)
        }
        "record_type_create" => {
            let pid = project_id(ctx, a)?;
            let k = kind(arg(a, "baseKind")?)?;
            let n = arg(a, "name")?;
            let r = ctx.archive.create_record_type(&pid, k, n.to_string())?;
            Ok(serde_json::to_value(r)?)
        }
        _ => Err(format!("Неизвестный инструмент: {name}").into()),
    }
}
