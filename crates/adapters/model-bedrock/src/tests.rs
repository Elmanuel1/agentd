//! The client against a stand-in Bedrock on this machine.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_common::{RegionalConfig, regional_config};
use aws_credential_types::provider::SharedCredentialsProvider;
use aws_credential_types::provider::token::SharedTokenProvider;
use aws_credential_types::{Credentials, Token};
use aws_smithy_runtime_api::client::auth::AuthSchemeId;
use engine::model::retry::Retry;
use engine::model::{Block, Compact, CompactionMode, ErrorClass, Message, Role};
use serde_json::{Value, json};
use test_support::LogLines;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

mod converse_request;
mod role;

const SCENARIOS: &str = include_str!("../../../../.specs/bedrock-provider/test-scenarios.md");
const HAIKU: &str = "us.anthropic.claude-haiku-4-5-20251001-v1:0";
const NOVA: &str = "amazon.nova-pro-v1:0";
const SECRETS: [&str; 3] = ["CANARY-secret-key", "CANARY-session-token", "Signature="];

const CONVERSE_REPLY: &str = r#"{"output":{"message":{"role":"assistant","content":[{"text":"ok"}]}},
    "stopReason":"end_turn","usage":{"inputTokens":3,"outputTokens":1,"totalTokens":4},"metrics":{"latencyMs":1}}"#;
const INVOKE_REPLY: &str = r#"{"model":"claude-haiku-4-5","content":[{"type":"text","text":"ok"}],
    "stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":1}}"#;

/// Answers each connection with the next of its raw responses, the last one
/// again once they run out, and keeps the requests. An empty response closes
/// the connection.
struct Bedrock {
    endpoint: String,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Bedrock {
    async fn answering(responses: Vec<String>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = asked.clone();
        tokio::spawn(async move {
            for n in 0.. {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                let request = read_request(&mut socket).await;
                kept.lock().unwrap().push(request);
                let response = responses.get(n).or(responses.last()).cloned().unwrap_or_default();
                socket.write_all(response.as_bytes()).await.ok();
                socket.shutdown().await.ok();
            }
        });
        Self { endpoint, asked }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    fn config(&self) -> BedrockConfig {
        BedrockConfig {
            region: "eu-west-2".into(),
            role_arn: None,
            endpoint: Some(self.endpoint.clone()),
            bearer_token_set: false,
        }
    }

    async fn model(&self) -> BedrockModel {
        let credentials = Credentials::new("AKID", SECRETS[0], Some(SECRETS[1].into()), None, "test");
        self.model_as(SharedCredentialsProvider::new(credentials)).await
    }

    async fn model_as(&self, credentials: SharedCredentialsProvider) -> BedrockModel {
        let config = self.config();
        let RegionalConfig { client, base } = regional_config(&config.region, None).await;
        let client = client.into_builder().credentials_provider(credentials).build();
        BedrockModel::over(&config, &RegionalConfig { client, base }).unwrap()
    }
}

/// One HTTP request, whole.
async fn read_request(socket: &mut tokio::net::TcpStream) -> String {
    let mut request = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let read = socket.read(&mut chunk).await.unwrap_or(0);
        request.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&request).into_owned();
        let whole = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
            let length =
                head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ")?.parse().ok());
            body.len() >= length.unwrap_or(0)
        });
        if whole || read == 0 {
            return text;
        }
    }
}

fn response(status: u16, headers: &str, body: &str) -> String {
    let length = body.len();
    format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\nconnection: close\r\n{headers}content-length: {length}\r\n\r\n{body}"
    )
}

fn ok(model: &str) -> String {
    response(200, "", if model == HAIKU { INVOKE_REPLY } else { CONVERSE_REPLY })
}

fn request(model: &str) -> ModelRequest {
    let messages = vec![Message { role: Role::User, content: vec![Block::text("CANARY-prompt")] }];
    ModelRequest {
        model: model.into(),
        system: "CANARY-system".into(),
        messages,
        max_tokens: 100,
        ..ModelRequest::default()
    }
}

async fn complete(model: &BedrockModel, req: ModelRequest) -> Result<ModelResponse, ModelError> {
    NativeModelClient::complete(model, req).await
}

/// The `bedrock: a model call failed` lines.
fn failures(lines: &LogLines) -> Vec<Value> {
    lines.holding("bedrock: a model call failed")
}

#[tokio::test]
async fn each_model_goes_to_its_api_in_the_region_signed_with_sigv4() {
    for (model, path) in [
        (HAIKU, "POST /model/us.anthropic.claude-haiku-4-5-20251001-v1%3A0/invoke "),
        (NOVA, "POST /model/amazon.nova-pro-v1%3A0/converse "),
    ] {
        let bedrock = Bedrock::answering(vec![ok(model)]).await;
        let reply = complete(&bedrock.model().await, request(model)).await.unwrap();
        assert_eq!((reply.content, reply.usage.input_tokens), (vec![Block::text("ok")], 3));
        let asked = bedrock.asked();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].starts_with(path), "{}", asked[0]);
        let head = asked[0].to_lowercase();
        assert!(head.contains("authorization: aws4-hmac-sha256 credential=akid/"), "{head}");
        assert!(head.contains("/eu-west-2/bedrock/aws4_request"), "{head}");
    }
}

#[tokio::test]
async fn e21_a_bearer_token_and_a_preference_for_it_change_no_signature() {
    let bedrock = Bedrock::answering(vec![ok(NOVA)]).await;
    let mut regional = regional_config("eu-west-2", None).await;
    let token = SharedTokenProvider::new(Token::new("CANARY-bearer", None));
    let client = regional.client.into_builder().token_provider(token);
    let client = client.auth_scheme_preference([AuthSchemeId::new("httpBearerAuth")]);
    let credentials = Credentials::new("AKID", SECRETS[0], None, None, "test");
    regional.client = client.credentials_provider(SharedCredentialsProvider::new(credentials)).build();
    let model = BedrockModel::over(&bedrock.config(), &regional).unwrap();
    complete(&model, request(NOVA)).await.unwrap();
    let asked = bedrock.asked()[0].to_lowercase();
    assert!(asked.contains("authorization: aws4-hmac-sha256") && !asked.contains("canary-bearer"), "BR-57");
}

/// Every row of table D that comes with a response: the error it becomes, the
/// wait it asks for, and its one log line. D81 to D86 have none (`failure`).
#[tokio::test]
async fn d_scenarios() {
    let mut rows = 0;
    let row = |l: &&str| l.strip_prefix("| D").is_some_and(|rest| rest.starts_with(char::is_numeric));
    for line in SCENARIOS.lines().filter(row) {
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        let [scenario, api, answers, retry_after, expected, _] = cells.as_slice() else { panic!("{line}") };
        let model = if *api == "InvokeModel" { HAIKU } else { NOVA };
        let waits = *retry_after == "`retry-after: 2`";
        let wait = if waits { "retry-after: 2\r\n" } else { "" };
        let words: Vec<&str> = answers.split_whitespace().collect();
        let status = words.iter().find_map(|w| w.parse::<u16>().ok()).unwrap_or(400);
        let coded = |code: &str| {
            let headers = format!("x-amzn-errortype: {code}\r\nx-amzn-requestid: req-1\r\n{wait}");
            response(status, &headers, "{\"message\":\"because\"}")
        };
        let raw = match *answers {
            a if a.contains("no error code") => response(status, wait, "<html>"),
            "connection reset before a response" => String::new(),
            "body read fails mid-response" => {
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n{wait}content-length: 999\r\n\r\n{{"
                )
            }
            "a 200 whose body does not parse" => response(200, wait, "{not json"),
            a if a.starts_with("clock skew: ") => coded(words[2]),
            a if a.contains("connect timeout")
                || a.contains("credential lookup")
                || a.contains("bad input") =>
            {
                continue;
            }
            _ => coded(words[0]),
        };
        let bedrock = Bedrock::answering(vec![raw]).await;
        let model_client = bedrock.model().await;
        let (lines, _guard) = LogLines::capture();
        let error = complete(&model_client, request(model)).await.unwrap_err();
        let class = if expected.starts_with("retryable") { ErrorClass::Retryable } else { ErrorClass::Fatal };
        assert_eq!(error.class, class, "{scenario}: {error}");
        assert_eq!(error.after, waits.then_some(Duration::from_secs(2)), "{scenario}: {error}");
        assert_eq!(bedrock.asked().len(), 1, "{scenario}: the SDK does not retry");
        let failures = failures(&lines);
        assert_eq!(failures.len(), 1, "{scenario}: {failures:?}");
        let fields = &failures[0];
        let kind = match *answers {
            a if a.contains("no error code") => "ServiceError",
            "connection reset before a response" => "DispatchFailure",
            "body read fails mid-response" => "ResponseError",
            "a 200 whose body does not parse" if model == HAIKU => "parse_error",
            "a 200 whose body does not parse" => "ResponseError",
            a if a.starts_with("clock skew: ") => words[2],
            _ => words[0],
        };
        let answered = match *answers {
            "connection reset before a response" => Value::Null,
            "body read fails mid-response" | "a 200 whose body does not parse" => json!(200),
            _ => json!(status),
        };
        let api = if model == HAIKU { "invoke" } else { "converse" };
        assert_eq!(error.kind, kind, "{scenario}: {error}");
        let logged = ["model", "api", "code", "class", "status", "wait_ms"].map(|f| fields[f].clone());
        let wait_ms = if waits { json!(2_000) } else { Value::Null };
        let said = [json!(model), json!(api), json!(kind), json!(class.as_str()), answered, wait_ms];
        assert_eq!(logged, said, "{scenario}");
        let page = answers.contains("no error code");
        let unparsed = *answers == "a 200 whose body does not parse";
        assert_eq!(fields["error"].as_str().unwrap().contains("{not json"), unparsed, "{scenario}: {fields}");
        assert_eq!(fields["error"].as_str().unwrap().contains("<html>"), page, "{scenario}: {fields}");
        let told = error.to_string();
        assert!(
            !told.contains("<html>") && !told.contains("{not json") && error.logged,
            "{scenario}: {told}"
        );
        let named =
            ["ERROR", "WARN", "INFO"].into_iter().find(|l| expected.contains(&format!("one {l} line")));
        assert_eq!(fields["level"].as_str(), named, "{scenario}: {expected}");
        if error.message.contains("because") {
            assert!(error.message.contains(&status.to_string()), "{scenario}: {error}");
            assert_eq!(
                (&fields["error"], &fields["request_id"]),
                (&json!("because"), &json!("req-1")),
                "{scenario}"
            );
        }
        rows += 1;
    }
    assert_eq!(rows, 88);
}

#[tokio::test]
async fn a_messages_answer_with_no_content_list_is_one_failed_attempt() {
    let bedrock = Bedrock::answering(vec![response(200, "", r#"{"message":"busy"}"#)]).await;
    let (lines, _guard) = LogLines::capture();
    let error = complete(&bedrock.model().await, request(HAIKU)).await.unwrap_err();
    assert_eq!((error.kind.as_str(), error.class), ("parse_error", ErrorClass::Retryable));
    assert!(!error.to_string().contains("busy") && error.logged, "{error}");
    let logged = failures(&lines);
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0]["error"].as_str().unwrap().contains("busy"), "{logged:?}");
}

#[tokio::test]
async fn e49_e148_the_longer_of_the_two_retry_headers_is_the_wait() {
    for (headers, wait) in
        [("x-amz-retry-after: 2000\r\n", 2_000), ("x-amz-retry-after: 500\r\nretry-after: 3\r\n", 3_000)]
    {
        let headers = format!("x-amzn-errortype: ThrottlingException\r\n{headers}");
        let bedrock = Bedrock::answering(vec![response(429, &headers, "{}")]).await;
        let error = complete(&bedrock.model().await, request(HAIKU)).await.unwrap_err();
        assert_eq!(error.after, Some(Duration::from_millis(wait)));
    }
}

#[tokio::test]
async fn d83_e74_missing_credentials_are_retryable_and_found_once_they_appear() {
    #[derive(Debug, Default)]
    struct Late(std::sync::atomic::AtomicBool);
    impl aws_credential_types::provider::ProvideCredentials for Late {
        fn provide_credentials<'a>(&'a self) -> aws_credential_types::provider::future::ProvideCredentials<'a>
        where
            Self: 'a,
        {
            use aws_credential_types::provider::{error::CredentialsError, future::ProvideCredentials};
            let ready = self.0.swap(true, std::sync::atomic::Ordering::SeqCst);
            ProvideCredentials::ready(match ready {
                true => Ok(Credentials::new("AKID", "k", None, None, "test")),
                false => Err(CredentialsError::not_loaded("none")),
            })
        }
    }
    let bedrock = Bedrock::answering(vec![ok(NOVA)]).await;
    let model = bedrock.model_as(SharedCredentialsProvider::new(Late::default())).await;
    let error = complete(&model, request(NOVA)).await.unwrap_err();
    assert_eq!((error.class, error.kind.as_str()), (ErrorClass::Retryable, "DispatchFailure"));
    complete(&model, request(NOVA)).await.unwrap();
}

#[tokio::test]
async fn e16_the_client_leaves_the_retries_and_the_deadline_to_the_loop() {
    let model = Bedrock::answering(Vec::new()).await.model().await;
    let config = model.client.config();
    assert_eq!(config.retry_config().unwrap().max_attempts(), 1);
    let timeouts = config.timeout_config().unwrap();
    assert_eq!(timeouts.connect_timeout(), Some(Duration::from_millis(3_100)));
    assert_eq!((timeouts.operation_timeout(), timeouts.operation_attempt_timeout()), (None, None));
}

#[tokio::test]
async fn e21_a_bearer_token_in_the_environment_is_one_warning() {
    let config =
        BedrockConfig { region: "eu-west-2".into(), role_arn: None, endpoint: None, bearer_token_set: true };
    let mut regional = regional_config(&config.region, None).await;
    regional.base = None;
    let (lines, _guard) = LogLines::capture();
    crate::start::announce(config, regional).await;
    let text = lines.text();
    let warned: Vec<&str> = text.lines().filter(|l| l.contains("\"WARN\"")).collect();
    assert_eq!(warned.len(), 1, "{text}");
    assert!(warned[0].contains("AWS_BEARER_TOKEN_BEDROCK is ignored"));
    assert!(text.contains("\"endpoint\":\"regional\""), "E101");
}

#[tokio::test]
async fn e115_a_checkpoint_block_the_model_refuses_goes_again_once_as_text() {
    let refused = response(400, "x-amzn-errortype: ValidationException\r\n", "{\"message\":\"no\"}");
    let bedrock = Bedrock::answering(vec![refused, ok(HAIKU)]).await;
    let block = Block::Compaction { content: "so far".into(), signature: "s".into() };
    let messages = vec![
        Message { role: Role::Assistant, content: vec![block] },
        Message { role: Role::User, content: vec![Block::text("go on")] },
    ];
    let req = ModelRequest { messages, compaction_blocks: true, ..request(HAIKU) };
    complete(&bedrock.model().await, req).await.unwrap();
    let asked = bedrock.asked();
    assert_eq!(asked.len(), 2);
    assert!(asked[0].contains("anthropic_beta") && asked[0].contains("\"type\":\"compaction\""));
    assert!(!asked[1].contains("anthropic_beta") && !asked[1].contains("\"type\":\"compaction\""));
    assert!(asked[1].contains("so far"));
}

#[tokio::test]
async fn e17_e24_e25_no_line_or_debug_output_holds_a_prompt_or_a_credential() {
    let long = format!("line one\\n\\u001b[31m{}", "x".repeat(2_000));
    let headers = "x-amzn-errortype: ValidationException\r\n";
    let refused = response(400, headers, &format!("{{\"message\":\"{long}\"}}"));
    let bedrock = Bedrock::answering(vec![refused, ok(NOVA)]).await;
    let model = bedrock.model().await;
    let (lines, _guard) = LogLines::capture();
    let error = complete(&model, request(NOVA)).await.unwrap_err();
    complete(&model, request(NOVA)).await.unwrap();
    let whole = format!("line one\n\u{1b}[31m{}", "x".repeat(2_000));
    assert!(error.message.contains(&whole));
    assert_eq!(failures(&lines)[0]["error"], json!(whole), "whole, on one line");
    let ours: String = lines.text().lines().filter(|l| l.contains("model_bedrock")).collect();
    assert!(ours.contains("bedrock: a request"), "E23");
    let debug = format!("{model:?}");
    assert!(debug.contains("eu-west-2") && debug.contains(aws_common::authority(&bedrock.endpoint)));
    for secret in SECRETS.into_iter().chain(["CANARY-prompt", "CANARY-system"]) {
        assert!(!ours.contains(secret) && !debug.contains(secret), "{secret}");
    }
}

#[tokio::test(start_paused = true)]
async fn e13_e46_e71_a_model_s_limits_are_the_list_last_read_s_and_a_model_it_lacks_has_none() {
    let list = |window: u64| {
        json!({NOVA: {"litellm_provider": "bedrock_converse", "mode": "chat",
        "max_input_tokens": window, "max_output_tokens": 10_000,
        "input_cost_per_token": 8e-07, "output_cost_per_token": 3.2e-06}})
    };
    let bedrock = Bedrock::answering(Vec::new()).await;
    let model = bedrock.model().await;
    let unread = NativeModelClient::limits(&model, NOVA).await.unwrap_err();
    assert_eq!(unread.class, ErrorClass::Retryable, "E72: before the first read");
    assert!(unread.after.is_some());
    let install = |window| shared::prices::install(shared::prices::Feed::parse(&list(window), None));
    let retry = Retry { attempts: 100, first: Duration::from_millis(1), deadline: Duration::from_secs(10) };
    let installs = async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        install(200_000);
    };
    let (read, ()) = tokio::join!(retry.limits(&model, NOVA), installs);
    assert_eq!(read.unwrap().window, 200_000, "E71: an attempt after the read finds them");
    install(300_000);
    let limits = NativeModelClient::limits(&model, NOVA).await.unwrap();
    assert_eq!((limits.window, limits.max_tokens(None)), (300_000, 10_000), "E112");
    let error = NativeModelClient::limits(&model, "amazon.unlisted-v1:0").await.unwrap_err();
    assert_eq!(error.class, ErrorClass::Fatal);
    assert!(error.message.contains("amazon.unlisted-v1:0") && bedrock.asked().is_empty());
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
            let compact =
                compacts.then(|| Compact { mode: CompactionMode::Handoff, instructions: "sum up".into() });
            let named = ModelRequest { end_user: "CANARY-name".into(), compact, ..request(model) };
            complete(&bedrock.model().await, named).await.unwrap();
            let asked = bedrock.asked();
            assert!(asked.len() == 1 && !asked[0].contains("CANARY-name"), "{}: {model}", row["ID"]);
        }
    }
}
