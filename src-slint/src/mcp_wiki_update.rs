use super::*;
use crate::world::article_reading::Reading;
use writer_archive_core::storage::Error::Input;

pub(super) fn definition() -> Tool {
    tool(
        "wiki_update",
        "Точечная правка самостоятельного утверждения в статье, полученной через wiki_get. Сначала получите статью через wiki_get и передайте unit — номер утверждения в порядке всех statements (с 1). expectedText — исходный точный текст, text — непустая замена. Ссылки на источники сохраняются. Убедитесь, что они подтверждают новый текст. Будут отклонены изменения составных абзацев и выводов.",
        1,
        json!({
            "projectId": {"type": "string", "description": "Идентификатор проекта"},
            "recordId": {"type": "string", "description": "Идентификатор записи"},
            "unit": {"type": "integer", "minimum": 1, "description": "Номер утверждения с 1 по порядку всех statements"},
            "expectedText": {"type": "string", "description": "Исходный точный текст утверждения"},
            "text": {"type": "string", "description": "Непустой текст замены"}
        }),
        &["projectId", "recordId", "unit", "expectedText", "text"],
    )
}

pub(super) fn update(ctx: &Context, a: &Value) -> R<Value> {
    let pid = arg(a, "projectId")?.to_string();
    let rid = arg(a, "recordId")?.to_string();
    let expected = arg(a, "expectedText")?;
    let text = arg(a, "text")?.trim();
    if text.is_empty() {
        return Err("Параметр 'text' должен быть непустой строкой.".into());
    }
    let unit = a
        .get("unit")
        .and_then(Value::as_u64)
        .filter(|&u| u >= 1)
        .and_then(|u| usize::try_from(u).ok())
        .ok_or("Параметр 'unit' должен быть положительным целым числом.")?;
    ctx.archive.update_wiki_article(&pid, &rid, |current| {
        let mut doc = current.ok_or_else(|| Input("Статья для записи не найдена.".into()))?;
        if doc["proposal"]["record_id"] != json!(rid) {
            return Err(Input("proposal.record_id не совпадает с recordId.".into()));
        }
        let proposal: ArticleProposal = serde_json::from_value(doc["proposal"].clone())?;
        let (mut count, mut found) = (0usize, None);
        for (si, section) in proposal.sections.iter().enumerate() {
            for (i, st) in section.statements.iter().enumerate() {
                count += 1;
                if count == unit {
                    if st.kind != StatementKind::Direct {
                        return Err(Input("Выберите прямое утверждение вместо вывода.".into()));
                    }
                    if st.text != expected {
                        return Err(Input("Текст изменился. Получите актуальную версию через wiki_get.".into()));
                    }
                    if st.cited_fact_ids.is_empty() {
                        return Err(Input("Утверждение не имеет ссылок cited_fact_ids.".into()));
                    }
                    found = Some((si, i));
                } else if st.text == text {
                    return Err(Input("Такой текст уже есть в статье.".into()));
                }
            }
        }
        let (si, i) = found.ok_or_else(|| Input(format!("Утверждение с номером {unit} не найдено.")))?;
        doc["proposal"]["sections"][si]["statements"][i]["text"] = json!(text);
        if !doc["reading"].is_null() {
            let before: Reading = serde_json::from_value(doc["reading"].clone())?;
            if !before.validate(&proposal) {
                return Err(Input("Исходная статья не проходит проверку reading.".into()));
            }
            let mut hit = false;
            for key in ["paragraphs", "prose", "overview"] {
                if let Some(items) = doc["reading"].get_mut(key).and_then(Value::as_array_mut) {
                    for item in items {
                        let ids = item["units"].as_array().ok_or_else(|| Input("Элемент reading без списка units.".into()))?;
                        if !ids.contains(&json!(unit)) { continue; }
                        if ids.len() != 1 || item["text"] != expected || item["inference"] == true
                            || !item["fact"].as_str().unwrap_or("").is_empty() {
                            return Err(Input("Абзац объединяет несколько утверждений или содержит пересказ. Выберите отдельное утверждение.".into()));
                        }
                        item["text"] = json!(text);
                        hit |= key == "paragraphs";
                    }
                }
            }
            if !hit {
                return Err(Input("В reading не найден абзац с этим утверждением.".into()));
            }
            let changed: ArticleProposal = serde_json::from_value(doc["proposal"].clone())?;
            if !serde_json::from_value::<Reading>(doc["reading"].clone())?.validate(&changed) {
                return Err(Input("Статья не проходит проверку reading после замены.".into()));
            }
        }
        Ok(doc)
    })?;
    Ok(json!({"recordId": rid, "unit": unit, "text": text}))
}
