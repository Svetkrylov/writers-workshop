use super::*;

fn test_context() -> (tempfile::TempDir, Context) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("projects");
    let ctx = Context {
        archive: Archive::new(root.clone()).unwrap(),
        root,
        project: None,
        files: None,
        level: 1,
    };
    (temp, ctx)
}

fn create_project(ctx: &Context, name: &str) -> String {
    let result = invoke(ctx, "project_create", &json!({ "name": name })).unwrap();
    result["id"].as_str().unwrap().to_string()
}

fn create_record(ctx: &Context, project_id: &str, title: &str) -> String {
    let result = invoke(
        ctx,
        "record_create",
        &json!({
            "projectId": project_id,
            "record": {"kind": "character", "title": title}
        }),
    )
    .unwrap();
    result["id"].as_str().unwrap().to_string()
}

fn add_source(ctx: &Context, project_id: &str, title: &str, body: &str) -> String {
    let result = invoke(
        ctx,
        "source_add",
        &json!({
            "projectId": project_id,
            "title": title,
            "body": body
        }),
    )
    .unwrap();
    result["id"].as_str().unwrap().to_string()
}

#[test]
fn scoped_selection_and_level_gate() {
    let (_temp, mut ctx) = test_context();
    let first_id = create_project(&ctx, "Маяк");
    let second_id = create_project(&ctx, "Второй");

    ctx.project = Some(first_id.clone());

    let listed = invoke(&ctx, "projects_list", &json!({})).unwrap();
    let items = listed
        .as_array()
        .expect("projects_list should return an array");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].as_object().unwrap()["id"], json!(first_id));

    let foreign = invoke(&ctx, "project_info", &json!({ "projectId": second_id }));
    assert!(foreign.is_err(), "foreign project must be rejected");

    ctx.level = 0;
    let denied = invoke(
        &ctx,
        "record_create",
        &json!({
            "projectId": first_id,
            "record": {"kind": "character", "title": "Ким"}
        }),
    );
    assert!(denied.is_err(), "record_create must be rejected at level 0");
}

#[test]
fn wiki_add_end_to_end() {
    let (_temp, ctx) = test_context();
    let project_id = create_project(&ctx, "Маяк");
    let record_id = create_record(&ctx, &project_id, "Эн");
    let source_id = add_source(&ctx, &project_id, "Источник", "Ключ.\n\nМаяк.");

    for _ in 0..2 {
        invoke(
            &ctx,
            "wiki_add",
            &json!({
                "projectId": project_id,
                "recordId": record_id,
                "sections": [{
                    "heading": "История",
                    "statements": [{
                        "text": "Эн хранит ключ.",
                        "citations": [{"sourceId": source_id, "paragraph": 1}]
                    }]
                }]
            }),
        )
        .unwrap();
    }

    // Add a different statement referencing paragraph 2.
    invoke(
        &ctx,
        "wiki_add",
        &json!({
            "projectId": project_id,
            "recordId": record_id,
            "sections": [{
                "heading": "История",
                "statements": [{
                    "text": "Маяк виден.",
                    "citations": [{"sourceId": source_id, "paragraph": 2}]
                }]
            }]
        }),
    )
    .unwrap();

    let got = invoke(
        &ctx,
        "wiki_get",
        &json!({"projectId": project_id, "recordId": record_id}),
    )
    .unwrap();

    let paragraphs = got["stored"]["reading"]["paragraphs"]
        .as_array()
        .expect("paragraphs must be an array");
    assert_eq!(paragraphs.len(), 2);

    assert_eq!(paragraphs[0]["units"], json!([1]));
    assert_eq!(paragraphs[1]["units"], json!([2]));
    let before = got.clone();

    // Repeating with a citation to missing paragraph 99 must be rejected and leave article unchanged.
    let rejected = invoke(
        &ctx,
        "wiki_add",
        &json!({
            "projectId": project_id,
            "recordId": record_id,
            "sections": [{
                "heading": "История",
                "statements": [{
                    "text": "Неверная ссылка.",
                    "citations": [{"sourceId": source_id, "paragraph": 99}]
                }]
            }]
        }),
    );
    assert!(rejected.is_err(), "citation to missing paragraph must fail");

    let after = invoke(
        &ctx,
        "wiki_get",
        &json!({"projectId": project_id, "recordId": record_id}),
    )
    .unwrap();
    assert_eq!(
        before, after,
        "stored article must not change after rejected add"
    );

    invoke(
        &ctx,
        "wiki_update",
        &json!({
            "projectId": project_id,
            "recordId": record_id,
            "unit": 2,
            "expectedText": "Маяк виден.",
            "text": "Виден маяк."
        }),
    )
    .unwrap();

    let stale = invoke(
        &ctx,
        "wiki_update",
        &json!({
            "projectId": project_id,
            "recordId": record_id,
            "unit": 2,
            "expectedText": "Маяк виден.",
            "text": "Виден маяк."
        }),
    );
    assert!(
        stale.is_err(),
        "stale wiki_update must be rejected after text changed"
    );

    let updated = invoke(
        &ctx,
        "wiki_get",
        &json!({"projectId": project_id, "recordId": record_id}),
    )
    .unwrap();

    assert_eq!(
        updated["stored"]["proposal"]["sections"][1]["statements"][0]["text"],
        json!("Виден маяк.")
    );
    assert_eq!(
        updated["stored"]["reading"]["paragraphs"][1]["text"],
        json!("Виден маяк.")
    );
    assert_eq!(
        updated["stored"]["reading"]["prose"][1]["text"],
        json!("Виден маяк.")
    );
    assert_eq!(
        updated["stored"]["reading"]["paragraphs"][0],
        after["stored"]["reading"]["paragraphs"][0]
    );
    assert_eq!(updated["stored"]["citations"], after["stored"]["citations"]);
    assert_eq!(
        updated["stored"]["proposal"]["sections"][1]["statements"][0]["cited_fact_ids"],
        after["stored"]["proposal"]["sections"][1]["statements"][0]["cited_fact_ids"]
    );
}

#[test]
fn jsonrpc_session_lifecycle() {
    let (_temp, ctx) = test_context();
    let mut session = Session::default();

    // tools/list before initialize (with id) must return an error.
    let early = dispatch(
        &ctx,
        &mut session,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {}
        }),
    )
    .expect("id-bearing request must return a response");
    assert!(
        early.get("error").is_some(),
        "tools/list before initialize must error"
    );

    // initialize with 2025-11-25 works.
    let init = dispatch(
        &ctx,
        &mut session,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "initialize",
            "params": {"protocolVersion": "2025-11-25"}
        }),
    )
    .expect("initialize must return a response");
    assert!(init.get("error").is_none(), "initialize must succeed");
    assert_eq!(init["result"]["protocolVersion"], json!("2025-11-25"));

    // Notification tools/call project_create without id must create nothing and return None.
    let notification = dispatch(
        &ctx,
        &mut session,
        &json!({
            "jsonrpc": "2.0",
            "method": "tools/call",
            "params": {
                "name": "project_create",
                "arguments": {"name": "Маяк"}
            }
        }),
    );
    assert!(
        notification.is_none(),
        "notification must not produce a response"
    );

    // projects_list must be empty because the notification did not create a project.
    let listed = invoke(&ctx, "projects_list", &json!({})).unwrap();
    let items = listed
        .as_array()
        .expect("projects_list should return an array");
    assert!(items.is_empty(), "notification must not create projects");
}
