use super::*;

fn world_of(ctx: &Context, a: &Value) -> R<World> {
    Ok(ctx.archive.world(arg(a, "projectId")?)?)
}
fn cut_of(a: &Value) -> writer_archive_core::library::Cut {
    writer_archive_core::library::Cut {
        year: a.get("year").and_then(Value::as_i64).map(|v| v as i32),
        chapter: a.get("chapter").and_then(Value::as_u64).map(|v| v as usize),
        include_unknown: a
            .get("includeUnknown")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

fn visible(ctx: &Context, a: &Value) -> R<World> {
    let world = world_of(ctx, a)?;
    let atlas = ctx.archive.atlas(&world)?;
    Ok(atlas.project(&world, cut_of(a)))
}

fn relation_json(e: &Relation) -> Value {
    let mut v = json!({
        "id": e.id,
        "relationId": e.id,
        "sourceId": e.source_id,
        "targetId": e.target_id,
        "label": e.label,
        "directed": e.directed,
        "endUnknown": e.end_unknown,
    });
    if let Some(s) = &e.start_event_id {
        v["startEventId"] = json!(s);
    }
    if let Some(s) = &e.end_event_id {
        v["endEventId"] = json!(s);
    }
    if let Some(ev) = &e.evidence {
        v["evidence"] = json!({"sourceId": ev.source_id, "paragraph": ev.paragraph});
    }
    v
}

fn line_json(l: &writer_archive_core::library::Line) -> Value {
    json!({
        "title": l.title,
        "text": l.text,
        "link": l.link,
        "sourceId": l.src,
        "paragraph": l.p,
        "issue": l.issue,
    })
}

fn tag_filter(a: &Value) -> Option<&str> {
    opt(a, "tag").filter(|s| !s.is_empty())
}

fn node_matches(w: &World, id: &str, tag: Option<&str>) -> bool {
    match tag {
        None => true,
        Some(t) => w
            .records
            .iter()
            .find(|r| r.id == id)
            .is_some_and(|r| r.tags.iter().any(|x| x == t)),
    }
}

pub(super) fn tools() -> Vec<Tool> {
    vec![
        tool(
            "relations_list",
            "Список связей мира с фильтрами по записи, тегу и типу связи.",
            0,
            json!({
                "year": {"type": "integer","minimum":-2147483648,"maximum":2147483647}, "chapter": {"type": "integer","minimum":1},"includeUnknown":{"type":"boolean"},
                "projectId": {"type": "string"},
                "recordId": {"type": "string"},
                "tag": {"type": "string"},
                "label": {"type": "string"},
                "offset": {"type": "integer"},
                "limit": {"type": "integer"}
            }),
            &["projectId"],
        ),
        tool(
            "relation_create",
            "Создать связь между двумя записями.",
            1,
            json!({
                "projectId": {"type": "string"},
                "sourceId": {"type": "string"},
                "targetId": {"type": "string"},
                "label": {"type": "string"},
                "directed": {"type": "boolean"},
                "startEventId": {"type": ["string", "null"]},
                "endEventId": {"type": ["string", "null"]},
                "endUnknown": {"type": "boolean"},
                "evidence": {"type": ["object", "null"], "properties": {"sourceId": {"type": "string"}, "paragraph": {"type": "integer", "minimum": 1}}, "required": ["sourceId", "paragraph"]}
            }),
            &["projectId", "sourceId", "targetId", "label"],
        ),
        tool(
            "relation_update",
            "Изменить поля существующей связи, сохраняя остальные.",
            1,
            json!({
                "projectId": {"type": "string"},
                "relationId": {"type": "string"},
                "sourceId": {"type": "string"},
                "targetId": {"type": "string"},
                "label": {"type": "string"},
                "directed": {"type": "boolean"},
                "startEventId": {"type": ["string", "null"]},
                "endEventId": {"type": ["string", "null"]},
                "endUnknown": {"type": "boolean"},
                "evidence": {"type": ["object", "null"], "properties": {"sourceId": {"type": "string"}, "paragraph": {"type": "integer", "minimum": 1}}, "required": ["sourceId", "paragraph"]}
            }),
            &["projectId", "relationId"],
        ),
        tool(
            "relation_delete",
            "Удалить связь по её идентификатору.",
            2,
            json!({
                "projectId": {"type": "string"},
                "relationId": {"type": "string"}
            }),
            &["projectId", "relationId"],
        ),
        tool(
            "graph_path",
            "Найти путь между записями в графе связей.",
            0,
            json!({
                "year": {"type": "integer","minimum":-2147483648,"maximum":2147483647}, "chapter": {"type": "integer","minimum":1},"includeUnknown":{"type":"boolean"},
                "projectId": {"type": "string"},
                "sourceId": {"type": "string"},
                "targetId": {"type": "string"},
                "limit": {"type": "integer"},
                "tag": {"type": "string"}
            }),
            &["projectId", "sourceId", "targetId"],
        ),
        tool(
            "timeline_list",
            "Хронология событий мира с учётом среза.",
            0,
            json!({
                "projectId": {"type": "string"},
                "year": {"type": "integer","minimum":-2147483648,"maximum":2147483647},
                "chapter": {"type": "integer","minimum":1},
                "includeUnknown": {"type": "boolean"},
                "offset": {"type": "integer"},
                "limit": {"type": "integer"}
            }),
            &["projectId"],
        ),
        tool(
            "record_history",
            "История изменений записи по журналу.",
            0,
            json!({
                "projectId": {"type": "string"},
                "recordId": {"type": "string"},
                "year": {"type": "integer","minimum":-2147483648,"maximum":2147483647},
                "chapter": {"type": "integer","minimum":1},
                "includeUnknown": {"type": "boolean"}
            }),
            &["projectId", "recordId"],
        ),
        tool(
            "record_issues",
            "Замечания библиотеки по конкретной записи.",
            0,
            json!({
                "projectId": {"type": "string"},
                "recordId": {"type": "string"}
            }),
            &["projectId", "recordId"],
        ),
        tool(
            "issue_explain",
            "Сохранить пояснение к замечанию записи.",
            1,
            json!({
                "projectId": {"type": "string"},
                "recordId": {"type": "string"},
                "key": {"type": "string"},
                "text": {"type": "string"}
            }),
            &["projectId", "recordId", "key", "text"],
        ),
    ]
}

pub(super) fn call(ctx: &Context, name: &str, a: &Value) -> R<Value> {
    let project = |a: &Value| -> R<String> { Ok(arg(a, "projectId")?.to_owned()) };
    match name {
        "relations_list" => {
            let _ = project(a)?;
            let w = visible(ctx, a)?;
            let record = opt(a, "recordId");
            let tag = tag_filter(a);
            let label = opt(a, "label");
            let mut out = Vec::new();
            for e in &w.relations {
                if let Some(r) = record {
                    if e.source_id != r && e.target_id != r {
                        continue;
                    }
                }
                if let Some(l) = label {
                    if e.label != l {
                        continue;
                    }
                }
                if let Some(t) = tag {
                    let has = |id: &str| {
                        w.records
                            .iter()
                            .find(|r| r.id == id)
                            .is_some_and(|r| r.tags.iter().any(|x| x == t))
                    };
                    if !has(&e.source_id) && !has(&e.target_id) {
                        continue;
                    }
                }
                out.push(relation_json(e));
            }
            Ok(page(out, a))
        }
        "relation_create" | "relation_update" => {
            let pid = project(a)?;
            let update = name == "relation_update";
            let mut e = if update {
                let id = arg(a, "relationId")?;
                let world = world_of(ctx, a)?;
                world
                    .relations
                    .into_iter()
                    .find(|x| x.id == id)
                    .ok_or("Связь не найдена.")?
            } else {
                Relation {
                    id: String::new(),
                    source_id: String::new(),
                    target_id: String::new(),
                    label: String::new(),
                    directed: true,
                    start_event_id: None,
                    end_event_id: None,
                    end_unknown: false,
                    evidence: None,
                }
            };
            if let Some(v) = opt(a, "sourceId") {
                e.source_id = v.to_string();
            } else if !update {
                return Err("Не указан sourceId.".into());
            }
            if let Some(v) = opt(a, "targetId") {
                e.target_id = v.to_string();
            } else if !update {
                return Err("Не указан targetId.".into());
            }
            if let Some(v) = opt(a, "label") {
                e.label = v.to_string();
            } else if !update {
                return Err("Не указан label.".into());
            }
            if let Some(v) = a.get("directed").and_then(Value::as_bool) {
                e.directed = v;
            }
            if let Some(v) = a.get("startEventId") {
                e.start_event_id = if v.is_null() {
                    None
                } else if let Some(s) = v.as_str() {
                    Some(s.to_string())
                } else {
                    return Err("startEventId должен быть строкой или null.".into());
                };
            }
            if let Some(v) = a.get("endEventId") {
                e.end_event_id = if v.is_null() {
                    None
                } else if let Some(s) = v.as_str() {
                    Some(s.to_string())
                } else {
                    return Err("endEventId должен быть строкой или null.".into());
                };
            }
            if let Some(v) = a.get("endUnknown").and_then(Value::as_bool) {
                e.end_unknown = v;
            }
            if let Some(v) = a.get("evidence") {
                e.evidence = if v.is_null() {
                    None
                } else {
                    Some(serde_json::from_value(v.clone())?)
                };
            }
            let saved = ctx.archive.save_relation(&pid, e)?;
            Ok(relation_json(&saved))
        }
        "relation_delete" => {
            let pid = project(a)?;
            let id = arg(a, "relationId")?;
            ctx.archive.remove_relation(&pid, id)?;
            Ok(json!({"deleted": true, "relationId": id}))
        }
        "graph_path" => {
            let _ = project(a)?;
            let w = visible(ctx, a)?;
            let from = arg(a, "sourceId")?;
            let to = arg(a, "targetId")?;
            let limit = a
                .get("limit")
                .and_then(Value::as_u64)
                .map(|v| (v as usize).min(32))
                .unwrap_or(8);
            let tag = tag_filter(a);
            let mut adj: std::collections::HashMap<String, Vec<String>> =
                std::collections::HashMap::new();
            for e in &w.relations {
                adj.entry(e.source_id.clone())
                    .or_default()
                    .push(e.target_id.clone());
                if !e.directed {
                    adj.entry(e.target_id.clone())
                        .or_default()
                        .push(e.source_id.clone());
                }
            }
            let in_world = |id: &str| w.records.iter().any(|r| r.id == id);
            if !in_world(&from) || !in_world(&to) {
                return Ok(json!({"found": false, "path": []}));
            }
            if from == to {
                return Ok(json!({"found": true, "path": [from]}));
            }
            if limit == 0 {
                return Ok(json!({"found": false, "path": []}));
            }
            let mut queue: std::collections::VecDeque<(String, Vec<String>)> =
                std::collections::VecDeque::new();
            let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
            visited.insert(from.to_string());
            queue.push_back((from.to_string(), vec![from.to_string()]));

            while let Some((node, path)) = queue.pop_front() {
                if path.len() > limit {
                    continue;
                }
                if let Some(neighbors) = adj.get(&node) {
                    for next in neighbors {
                        if next == to {
                            let mut np = path.clone();
                            np.push(next.clone());
                            return Ok(json!({"found":true,"path":np}));
                        }
                        if !visited.insert(next.clone()) {
                            continue;
                        }
                        if !node_matches(&w, next, tag) {
                            continue;
                        }
                        let mut np = path.clone();
                        np.push(next.clone());
                        queue.push_back((next.clone(), np));
                    }
                }
            }
            Ok(json!({"found": false, "path": []}))
        }
        "timeline_list" => {
            let _ = project(a)?;
            let w = world_of(ctx, a)?;
            let atlas = ctx.archive.atlas(&w)?;
            let visible_world = atlas.project(&w, cut_of(a));
            let mut items: Vec<Value> = Vec::new();
            for r in &visible_world.records {
                if r.kind != Kind::Event {
                    continue;
                }
                let timing = &r.timing;
                items.push(json!({
                    "recordId": r.id,
                    "title": r.title,
                    "kind": r.kind,
                    "year": timing.year,
                    "endYear": timing.end_year,
                    "approximate": timing.approximate,
                    "label": timing.label,
                    "chapter": timing.chapter,
                    "anchorId": timing.anchor_id,
                    "order": timing.order,
                }));
            }
            items.sort_by(|x, y| {
                let kx = x.get("year").and_then(Value::as_i64).unwrap_or(i64::MIN);
                let ky = y.get("year").and_then(Value::as_i64).unwrap_or(i64::MIN);
                kx.cmp(&ky)
            });
            Ok(page(items, a))
        }
        "record_history" => {
            let _ = project(a)?;
            let id = arg(a, "recordId")?;
            let w = world_of(ctx, a)?;
            let atlas = ctx.archive.atlas(&w)?;
            let cut = cut_of(a);
            let lines = atlas.history(&w, id, cut);
            Ok(json!({
                "recordId": id,
                "items": lines.iter().map(line_json).collect::<Vec<_>>()
            }))
        }
        "record_issues" => {
            let _ = project(a)?;
            let id = arg(a, "recordId")?;
            let w = world_of(ctx, a)?;
            let atlas = ctx.archive.atlas(&w)?;
            let rec = w
                .records
                .iter()
                .find(|r| r.id == id)
                .ok_or("Запись не найдена.")?;
            let lines = atlas.issues(&w, rec);
            Ok(json!({
                "recordId": id,
                "items": lines.iter().map(line_json).collect::<Vec<_>>()
            }))
        }
        "issue_explain" => {
            let pid = project(a)?;
            let id = arg(a, "recordId")?;
            let key = arg(a, "key")?;
            let text = arg(a, "text")?.trim();
            if text.is_empty() {
                return Err("Введите пояснение к замечанию.".into());
            }
            ctx.archive.explain_issue(&pid, id, key, text)?;
            Ok(json!({"recordId": id, "key": key, "saved": true}))
        }
        other => Err(format!("Неизвестный инструмент: {other}").into()),
    }
}
