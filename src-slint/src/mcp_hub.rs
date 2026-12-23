use super::*;

type Handler = fn(&Context, &str, &Value) -> R<Value>;
fn groups() -> Vec<(Tool, Handler)> {
    let mut v = Vec::new();
    macro_rules! group {
        ($m:ident) => {
            v.extend($m::tools().into_iter().map(|t| (t, $m::call as Handler)))
        };
    }
    group!(catalog);
    group!(graph);
    group!(wiki);
    group!(sources);
    group!(writing);
    group!(maps);
    group!(media);
    group!(exchange);
    group!(analysis);
    v
}
const PROJECT_TOOLS: [&str; 3] = ["projects_list", "project_create", "project_import"];
const MAX_DEPTH: usize = 12;

fn has_file_prop(t: &Tool) -> bool {
    t.name == "comic_import"
        || t.schema
            .get("properties")
            .and_then(|p| p.get("file"))
            .is_some()
}

fn is_project_tool(name: &str) -> bool {
    !PROJECT_TOOLS.contains(&name)
}

fn visible(ctx: &Context, t: &Tool) -> bool {
    if t.level > ctx.level {
        return false;
    }
    if ctx.files.is_none() && has_file_prop(t) {
        return false;
    }
    if ctx.project.is_some() && matches!(t.name, "project_create" | "project_import") {
        return false;
    }
    true
}

fn canonical_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    let hyp = [8usize, 13, 18, 23];
    for (i, &c) in b.iter().enumerate() {
        if hyp.contains(&i) {
            if c != b'-' {
                return false;
            }
        } else if !c.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn is_link(p: &Path) -> bool {
    match std::fs::symlink_metadata(p) {
        Ok(m) => m.file_type().is_symlink(),
        Err(_) => false,
    }
}

fn project_ok(ctx: &Context, a: &Value) -> R<()> {
    let pid = a
        .get("projectId")
        .and_then(|v| v.as_str())
        .ok_or("не указан projectId")?;
    if !canonical_uuid(pid) {
        return Err("projectId должен быть каноническим UUID".into());
    }
    if let Some(cur) = ctx.project.as_deref() {
        if pid != cur {
            return Err("projectId не совпадает с активным проектом".into());
        }
    }
    let p = ctx.root.join(format!("{pid}.sqlite3"));
    if is_link(&p) {
        return Err("файл проекта является ссылкой".into());
    }
    Ok(())
}

fn check_type(v: &Value, ty: &str) -> bool {
    match ty {
        "string" => v.is_string(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        "boolean" => v.is_boolean(),
        "number" => v.is_number(),
        "integer" => v.as_i64().is_some() || v.as_u64().is_some(),
        "null" => v.is_null(),
        _ => true,
    }
}

fn check_type_field(v: &Value, t: &Value) -> bool {
    match t {
        Value::String(s) => check_type(v, s),
        Value::Array(arr) => arr
            .iter()
            .any(|x| x.as_str().map(|s| check_type(v, s)).unwrap_or(true)),
        _ => true,
    }
}

fn validate(v: &Value, schema: &Value, path: &str, depth: usize) -> R<()> {
    if depth > MAX_DEPTH {
        return Err(format!("слишком большая вложенность в {}", path).into());
    }
    let obj = match schema.as_object() {
        Some(o) => o,
        None => return Ok(()),
    };
    if obj.is_empty() {
        return Ok(());
    }
    if let Some(t) = obj.get("type") {
        if !check_type_field(v, t) {
            return Err(format!("неверный тип поля {}", path).into());
        }
    }
    if let Some(e) = obj.get("enum").and_then(|e| e.as_array()) {
        if !e.iter().any(|x| x == v) {
            return Err(format!("значение поля {} не входит в enum", path).into());
        }
    }
    if let Some(mn) = obj.get("minimum").and_then(|x| x.as_f64()) {
        if let Some(f) = v.as_f64() {
            if f < mn {
                return Err(format!("поле {} меньше минимума", path).into());
            }
        }
    }
    if let Some(mx) = obj.get("maximum").and_then(|x| x.as_f64()) {
        if let Some(f) = v.as_f64() {
            if f > mx {
                return Err(format!("поле {} больше максимума", path).into());
            }
        }
    }
    if let Some(keys) = obj.get("required").and_then(Value::as_array) {
        if let Some(fields) = v.as_object() {
            for name in keys.iter().filter_map(Value::as_str) {
                if !fields.contains_key(name) {
                    return Err(format!("отсутствует обязательное поле {path}.{name}").into());
                }
            }
        }
    }
    if let Some(items) = obj.get("items") {
        if let Some(arr) = v.as_array() {
            for it in arr {
                validate(it, items, &format!("{}[]", path), depth + 1)?;
            }
        }
    }
    if let Some(props) = obj.get("properties").and_then(|p| p.as_object()) {
        if let Some(o) = v.as_object() {
            for (k, val) in o {
                if let Some(ps) = props.get(k) {
                    validate(val, ps, &format!("{}.{}", path, k), depth + 1)?;
                } else if !props.is_empty()
                    && obj.get("additionalProperties") == Some(&Value::Bool(false))
                {
                    return Err(format!("неизвестное поле {}", k).into());
                }
            }
        }
    }
    Ok(())
}

fn validate_input(t: &Tool, a: &Value) -> R<()> {
    let obj = a.as_object().ok_or("аргументы должны быть объектом")?;
    let schema = &t.schema;
    if let Some(props) = schema.get("properties").and_then(|p| p.as_object()) {
        for (k, _) in obj {
            if !props.contains_key(k) {
                return Err(format!("неизвестное поле {}", k).into());
            }
        }
    }
    validate(a, schema, "args", 0)?;
    Ok(())
}

pub(super) fn list(ctx: &Context) -> Vec<Value> {
    groups()
        .into_iter()
        .filter(|(t, _)| visible(ctx, t))
        .map(|(t, _)| {
            let destructive = t.level >= 2
                || matches!(
                    t.name,
                    "record_update"
                        | "wiki_update"
                        | "record_archive"
                        | "relation_update"
                        | "manuscript_update"
                        | "manuscript_archive"
                        | "map_update"
                        | "marker_save"
                        | "analysis_apply"
                        | "issue_explain"
                        | "analysis_exclude"
                );
            json!({
                "name": t.name,
                "description": t.desc,
                "inputSchema": t.schema,
                "annotations": {
                    "readOnlyHint": t.level == 0,
                    "destructiveHint": destructive,
                    "openWorldHint": false
                }
            })
        })
        .collect()
}

pub(super) fn invoke(ctx: &Context, name: &str, a: &Value) -> R<Value> {
    let (tool, f) = groups()
        .into_iter()
        .find(|(t, _)| t.name == name)
        .ok_or_else(|| format!("неизвестный инструмент {}", name))?;
    if !visible(ctx, &tool) {
        return Err(format!("инструмент {} недоступен", name).into());
    }
    validate_input(&tool, a)?;
    if is_project_tool(name) {
        project_ok(ctx, a)?;
    }
    f(ctx, name, a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn ctx(project: Option<&str>, files: Option<&str>, level: u8) -> Context {
        Context {
            archive: Archive::new(std::env::temp_dir()).unwrap(),
            root: PathBuf::from("/tmp"),
            project: project.map(|s| s.to_string()),
            files: files.map(|s| PathBuf::from(s)),
            level,
        }
    }

    #[test]
    fn visibility_subset_with_project_context() {
        let c = ctx(
            Some("11111111-1111-1111-1111-111111111111"),
            Some("/tmp"),
            2,
        );
        let names: HashSet<String> = list(&c)
            .into_iter()
            .filter_map(|v| v["name"].as_str().map(str::to_string))
            .collect();
        assert!(names.contains("projects_list"));
        assert!(names.contains("project_info"));
        assert!(!names.contains("project_create"));
        assert!(!names.contains("project_import"));
    }

    #[test]
    fn destructive_hint_covers_mutating_tools() {
        let c = ctx(None, None, 2);
        let destructive: std::collections::HashMap<String, bool> = list(&c)
            .into_iter()
            .filter_map(|v| {
                let name = v["name"].as_str()?.to_string();
                let hint = v["annotations"]["destructiveHint"].as_bool()?;
                Some((name, hint))
            })
            .collect();
        for name in [
            "record_update",
            "record_archive",
            "relation_update",
            "manuscript_update",
            "manuscript_archive",
            "map_update",
            "marker_save",
            "analysis_apply",
            "analysis_exclude",
        ] {
            if let Some(hint) = destructive.get(name) {
                assert!(*hint, "destructiveHint должен быть true для {}", name);
            }
        }
    }

    #[test]
    fn unique_names() {
        let mut seen = HashSet::new();
        for (t, _) in groups() {
            assert!(seen.insert(t.name), "дубликат имени {}", t.name);
            assert!(t
                .schema
                .get("properties")
                .map(|p| p.is_object())
                .unwrap_or(false));
        }
    }

    #[test]
    fn visibility_matches_level_and_files() {
        let c = ctx(None, None, 0);
        for v in list(&c) {
            let name = v["name"].as_str().unwrap();
            assert!(v["annotations"]["readOnlyHint"].as_bool().unwrap());
            assert!(!v["annotations"]["destructiveHint"].as_bool().unwrap());
            let (t, _) = groups().into_iter().find(|(t, _)| t.name == name).unwrap();
            assert!(t.level == 0);
            if has_file_prop(&t) {
                panic!("инструмент с file показан без ctx.files: {}", name);
            }
        }
    }

    #[test]
    fn hidden_tool_rejected() {
        let c = ctx(None, None, 0);
        for (t, _) in groups() {
            if !visible(&c, &t) {
                assert!(invoke(&c, &t.name, &json!({})).is_err());
                break;
            }
        }
    }

    #[test]
    fn foreign_project_rejected() {
        let c = ctx(Some("11111111-1111-1111-1111-111111111111"), None, 2);
        let r = invoke(
            &c,
            "projects_list",
            &json!({"projectId": "22222222-2222-2222-2222-222222222222"}),
        );
        assert!(r.is_err(), "projects_list не принимает projectId");
        let r = project_ok(
            &c,
            &json!({"projectId": "22222222-2222-2222-2222-222222222222"}),
        );
        assert!(r.is_err());
        let r = project_ok(&c, &json!({"projectId": "not-uuid"}));
        assert!(r.is_err());
    }

    #[test]
    fn unknown_args_rejected() {
        let (t, _) = groups()
            .into_iter()
            .find(|(t, _)| t.name == "projects_list")
            .unwrap();
        let r = validate_input(&t, &json!({"bogusField": 1}));
        assert!(r.is_err());
    }

    #[test]
    fn type_validation() {
        let t = Tool {
            name: "x",
            desc: "x",
            level: 0,
            schema: json!({
                "type": "object",
                "properties": {"n": {"type": "integer", "minimum": 0, "maximum": 10}},
                "required": ["n"]
            }),
        };
        assert!(validate_input(&t, &json!({"n": 5})).is_ok());
        assert!(validate_input(&t, &json!({"n": "5"})).is_err());
        assert!(validate_input(&t, &json!({"n": 99})).is_err());
        assert!(validate_input(&t, &json!({})).is_err());
    }
}
