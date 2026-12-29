//! The body Converse is sent.

use engine::model::ModelTool;

use super::*;

#[tokio::test]
async fn br_36_converse_is_sent_the_output_cap_and_each_tool() {
    let bedrock = Bedrock::answering(vec![ok(NOVA)]).await;
    let schema = json!({"type": "object", "properties": {"path": {"type": "string"}}});
    let tool = ModelTool { name: "read".into(), description: "reads".into(), input_schema: schema.clone() };
    let req = ModelRequest { tools: vec![tool], ..request(NOVA) };
    complete(&bedrock.model().await, req).await.unwrap();
    let asked = bedrock.asked();
    let (_, body) = asked[0].split_once("\r\n\r\n").unwrap();
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["inferenceConfig"], json!({"maxTokens": 100}));
    let spec = json!({"name": "read", "description": "reads", "inputSchema": {"json": schema}});
    assert_eq!(body["toolConfig"]["tools"], json!([{"toolSpec": spec}]));
}

#[tokio::test]
async fn naming_scenarios() {
    // UP-20: Bedrock is sent no name.
    let rows: Vec<_> = test_support::user_profile_scenarios("naming")
        .into_iter()
        .filter(|r| r["provider"] == "bedrock")
        .collect();
    assert_eq!(rows.len(), 24);
    for row in rows {
        let compacts = row["call"] == "compaction";
        for model in [HAIKU, NOVA] {
            let bedrock = Bedrock::answering(vec![ok(model)]).await;
            let compact = compacts.then(|| engine::model::Compact {
                mode: engine::model::CompactionMode::Handoff,
                instructions: "sum up".into(),
            });
            let named = ModelRequest { end_user: "CANARY-name".into(), compact, ..request(model) };
            complete(&bedrock.model().await, named).await.unwrap();
            let asked = bedrock.asked();
            assert!(asked.len() == 1 && !asked[0].contains("CANARY-name"), "{}: {model}", row["ID"]);
        }
    }
}
