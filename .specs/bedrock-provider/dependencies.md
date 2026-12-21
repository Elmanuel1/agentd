# Bedrock provider: dependencies

Every fact the design takes from a dependency, with its published source, read on 2026-12-20. Quotes are short
extracts. No row is ASSUMED.

## A. Amazon Bedrock, InvokeModel for Claude

Short keys: AWS-IM = https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_InvokeModel.html;
AWS-RR = https://docs.aws.amazon.com/bedrock/latest/userguide/model-parameters-anthropic-claude-messages-request-response.html;
A-RT = https://platform.claude.com/docs/en/build-with-claude/claude-on-amazon-bedrock-legacy;
AWS-OPUS55 = https://docs.aws.amazon.com/bedrock/latest/userguide/model-card-anthropic-claude-opus-5-5.html.

| # | Fact | Status | Evidence |
|---|---|---|---|
| A1 | InvokeModel is `POST /model/{modelId}/invoke`; the model is in the path, not the body. | VERIFIED | AWS-IM: "POST /model/{modelId}/invoke HTTP/1.1" |
| A2 | The body's `anthropic_version` is `bedrock-2023-05-31`, for the 5.x models too; `2026-10-21` is not documented in an InvokeModel body. | VERIFIED | AWS-RR: "The value must be `bedrock-2023-05-31`."; each 5.x model card's Invoke sample sends it; A-RT's Boto3 example for `global.anthropic.claude-opus-5-5` sends it |
| A3 | Betas go in the body's `anthropic_beta` array. Compaction (`compact-2026-09-04`, top-level `compaction`) works on InvokeModel and returns `stop_reason: "compaction"` with the counts in `usage.iterations`; Opus 5.5 and Fable 5.2 support it, Haiku 4.5 does not (400 "Extra inputs are not permitted"). | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/userguide/claude-messages-compaction.html: "requires the beta flag `compact-2026-09-04` in `anthropic_beta`"; AWS-OPUS55 Compaction row; Haiku 4.5 card: "Compaction supported, No" |
| A3b | Bedrock's model cards list `compact-2026-09-04` and `compact-2026-01-12` on bedrock-runtime for Fable 5.2, Opus 4.6 and Sonnet 4.6, as for Opus 5.5 (A3); Haiku 4.5's card says no compaction, and Anthropic's availability table lists no 4.5 model on any platform. Anthropic's table omits Fable 5.2, Opus 4.6 and Sonnet 4.6 for Bedrock; agentd follows the Bedrock cards, the platform's own source. An unsupported model gets 400 `compaction: Extra inputs are not permitted`. | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/userguide/model-card-anthropic-claude-fable-5-2.html, `...-opus-4-6.html`, `...-sonnet-4-6.html`: "Compaction using `bedrock-runtime` endpoint"; https://platform.claude.com/docs/en/build-with-claude/compaction-on-demand (Availability); https://docs.aws.amazon.com/bedrock/latest/userguide/claude-messages-compaction.html |
| A4 | Adaptive thinking with `display: "summarized"`, `budget_tokens` thinking for the 4.5 models, and block-level `cache_control` ephemeral are accepted in the InvokeModel body. | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/userguide/claude-messages-adaptive-thinking.html: "\"type\": \"adaptive\", \"display\": \"summarized\""; https://docs.aws.amazon.com/bedrock/latest/userguide/prompt-caching.html |
| A4b | `metadata` is absent from the InvokeModel request schema; the response reports `usage.cache_creation_input_tokens` and `usage.cache_read_input_tokens`; the response `model` string varies by page (base Bedrock id or Anthropic name), so nothing keys on it. | VERIFIED | AWS-RR request schema; https://docs.aws.amazon.com/bedrock/latest/userguide/claude-messages-fallback-credit.html Opus 5.5 response: `"cache_read_input_tokens": 42029`, `"model": "anthropic.claude-opus-5-5"`; extended-thinking page: `"model": "claude-haiku-4-5-20251001"` |
| A5 | Most Claude models have no in-region on-demand id on bedrock-runtime; a call needs an inference profile (`global.`, `us.`, `eu.`, `jp.`, `au.` prefixes). Opus 5.5 is in-region only in eu-west-2 and ap-northeast-2; Fable 5.2 has none. | VERIFIED | A-RT: "with on-demand throughput isn't supported"; AWS-OPUS55: "available only in `eu-west-2` (London) and `ap-northeast-2` (Seoul)" |
| A5b | Base ids: `anthropic.claude-{fable-5-2, opus-5-5, sonnet-5-5, haiku-5-5, opus-5, sonnet-5, opus-4-8, opus-4-7, sonnet-4-6}`, `anthropic.claude-opus-4-6-v1`, `anthropic.claude-opus-4-5-20251101-v1:0`, `anthropic.claude-sonnet-4-5-20250929-v1:0`, `anthropic.claude-haiku-4-5-20251001-v1:0`. Fable 5.1 and Fable 5 are not listed on Bedrock. | VERIFIED | A-RT model table: "global.anthropic.claude-opus-5-5 calls Claude Opus 5.5" |
| A6 | Bedrock exposes no context window or output maximum: `FoundationModelDetails` and `GetInferenceProfile` have no token fields, and Anthropic's Models API is not on Bedrock. | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/APIReference/API_FoundationModelDetails.html; A-RT: "API endpoints (Message Batches, Models, …)" |
| A6b | Limits: Fable 5.2, Opus, Sonnet and Haiku 5.5, Opus 5, Sonnet 5, Opus 4.6 to 4.8 and Sonnet 4.6 have a 1M window and 128K output; Opus 4.5, Sonnet 4.5 and Haiku 4.5 have 200K and 64K. | VERIFIED | https://platform.claude.com/docs/en/models/overview; AWS-OPUS55: "Context window: 1M tokens", "Max output tokens: 128K" |
| A7 | `modelId` accepts an inference profile or application inference profile ARN. The percent-encoding of an ARN in the path is not documented; Anthropic's SDK encodes it with `quote(model, safe=":")`. | VERIFIED (behaviour from SDK source; covered by a unit test of the encoded path and the first live call) | AWS-IM `modelId` pattern; anthropic-sdk-python `lib/bedrock/_client.py` |
| A8 | Request and response bodies may each be up to 25,000,000 bytes (Anthropic says 20 MB). | VERIFIED | AWS-IM: "Maximum length of 25000000."; A-RT: "Bedrock limits request payloads to 20 MB." |
| A9 | bedrock-mantle has no cross-region inference profiles and does not serve Fable 5.2. | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/userguide/endpoints.html capability table; https://platform.claude.com/docs/en/build-with-claude/claude-in-amazon-bedrock |
| A10 | Claude Platform on AWS is Anthropic-operated, needs an `anthropic-workspace-id` header and bills through AWS Marketplace. | VERIFIED | https://platform.claude.com/docs/en/build-with-claude/claude-platform-on-aws: "Model IDs are identical to the first-party Claude API." |
| A11 | Bearer tokens are the least preferred of Bedrock's authentication paths. | VERIFIED | claude-in-amazon-bedrock page: "bearer tokens are the least preferred of the three authentication paths" |
| A12 | Not on Bedrock: Files API, server tools, Skills, MCP connector, Batches, Models API. agentd's loop uses none of them (`turn/specs.rs:11` offers no server tools). | VERIFIED | A-RT "Features not supported" |
| A13 | Geo inference profiles cost 10% more than global from the 4.5 models on; prices are the same on runtime and mantle. | VERIFIED | A-RT: "Carry a 10 percent pricing premium over global endpoints" |
| A14 | Anthropic publishes no Bedrock prices; some Bedrock cache prices differ (Sonnet 5.5 cache reads 50% less). | VERIFIED | https://platform.claude.com/docs/en/about-claude/pricing: "For official pricing on … Amazon Bedrock, visit"; https://aws.amazon.com/bedrock/pricing/ |
| A15 | InvokeModel errors: 400 Validation and ServiceQuotaExceeded, 403 AccessDenied, 404 ResourceNotFound, 408 ModelTimeout, 424 ModelError, 429 Throttling and ModelNotReady, 500 InternalServer, 503 ServiceUnavailable; 529 overloaded. | VERIFIED | AWS-IM Errors; https://docs.aws.amazon.com/bedrock/latest/userguide/troubleshooting-api-error-codes.html |
| A16 | Retry 429, 500, 503 and 529 with exponential backoff and jitter; honour `Retry-After` when sent. A model's first use can return 403 for up to 15 minutes while its Marketplace subscription completes. | VERIFIED | troubleshooting page: "using retries with exponential backoff and random jitter"; https://docs.aws.amazon.com/bedrock/latest/userguide/model-access.html: "During this setup period (up to 15 minutes)" |
| A17 | Quotas are per model, TPM and sometimes RPM, adjustable on request; a request reserves input plus `max_tokens`; cache reads do not count. | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/userguide/quotas-runtime.html; https://docs.aws.amazon.com/bedrock/latest/userguide/quotas-token-burndown.html: "Total input tokens + max_tokens" |
| A18 | Output tokens burn the quota at 10x on Opus 5.5 and Fable 5.2, 5x on Haiku 4.5. | VERIFIED | AWS-OPUS55: "10x for output tokens"; Haiku 4.5 card: "5x for output tokens" |
| A19 | NAT gateways, VPC endpoints and NLBs drop idle connections after 350 seconds; keep TCP keepalive on, probing before 350 seconds (Linux's default idle time is 7,200 seconds). The SDK's 1-minute read timeout is too short; the 60-minute server timeout is stated for Claude 3.7 and 4 only. agentd's 600-second deadline and 16,000-token unstreamed cap stay. | VERIFIED | troubleshooting page: "fixed idle connection timeout of 350 seconds"; https://docs.aws.amazon.com/bedrock/latest/userguide/model-parameters-anthropic-claude-messages.html: "By default, AWS SDK clients timeout after 1 minute."; https://docs.kernel.org/networking/ip-sysctl.html: `tcp_keepalive_time` "Default: 2hours" |
| A20 | Calling through an inference profile needs `bedrock:InvokeModel` on the profile ARN and on the foundation model in every region it routes to; `bedrock:InferenceProfileArn` limits the model to that profile; a global profile's model ARN is `arn:aws:bedrock:::foundation-model/<id>`. | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/userguide/inference-profiles-prereq.html: "you must also specify the foundation model in each Region associated with it" |
| A21 | Marketplace actions are needed only for a model's first use in the account. | VERIFIED | model-access page: "These permissions are only required the first time a model is being used" |
| A22 | The VPC interface endpoint `com.amazonaws.<region>.bedrock-runtime` with private DNS needs no code change. | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/userguide/vpc-interface-endpoints.html: "Private DNS enabled – No code changes needed." |
| A23 | The Messages API's `count_tokens` accepts `tool_use` and `tool_result` blocks with no `tools`; whether `create` accepts them was not probed, since a create runs the model. | PARTLY VERIFIED | `ant messages count-tokens` probe, 2026-12-21: 82 input tokens without `tools`, 615 with one tool |

## B. Claude Code on Amazon Bedrock (the pattern agentd follows)

| # | Fact | Status | Evidence |
|---|---|---|---|
| B1 | `CLAUDE_CODE_USE_BEDROCK=1` turns it on; region from `AWS_REGION`, `AWS_DEFAULT_REGION`, the profile, then `us-east-1`; credentials from the default AWS SDK chain. | VERIFIED | https://code.claude.com/docs/en/amazon-bedrock: "Claude Code uses the default AWS SDK credential chain." |
| B2 | Cloud provider credentials rank first in authentication when the Bedrock switch is set; it is a provider switch, not per model. Its default is the Invoke API. | VERIFIED | https://code.claude.com/docs/en/authentication#authentication-precedence: "Cloud provider credentials, when CLAUDE_CODE_USE_BEDROCK... is set." |
| B3 | Default model ids are cross-region inference profiles prefixed from the region (`us.`, `eu.`, `apac.`, `us-gov.`, else `global.`), overridable by `ANTHROPIC_BEDROCK_REGION_PREFIX`; application inference profile ARNs are accepted per model; `ANTHROPIC_BEDROCK_BASE_URL` overrides the endpoint. | VERIFIED | amazon-bedrock page: "Pin specific model versions when deploying to multiple users."; https://code.claude.com/docs/en/env-vars |
| B4 | Its IAM policy names `bedrock:InvokeModel` and `InvokeModelWithResponseStream` on inference profiles and foundation models, and says the resource can be narrowed to specific profile ARNs. | VERIFIED | amazon-bedrock page: "you can limit the Resource to specific inference profile ARNs" |

## C. AWS SDK for Rust credentials and EKS

| # | Fact | Status | Evidence |
|---|---|---|---|
| C1 | The default chain is: env keys, shared files, web identity token, ECS/EKS container credentials, IMDSv2. | VERIFIED | https://docs.aws.amazon.com/sdk-for-rust/latest/dg/credproviders.html: "searches for credentials using the following predefined sequence" |
| C2 | EKS Pod Identity is supported from SDK release `release-2024-03-13` (aws-config 1.1.8); agentd locks aws-config 1.13.3. | VERIFIED | https://docs.aws.amazon.com/eks/latest/userguide/pod-id-minimum-sdk.html: "Rust – release-2024-03-13"; `Cargo.lock` |
| C3 | Pod Identity injects `AWS_CONTAINER_CREDENTIALS_FULL_URI=http://169.254.170.23/v1/credentials` and a token file; the agent listens on 169.254.170.23 and fd00:ec2::23 on port 80 (the URL names no port); no service-account annotation is needed. | VERIFIED | https://docs.aws.amazon.com/eks/latest/userguide/pod-id-how-it-works.html; https://docs.aws.amazon.com/eks/latest/userguide/service-accounts.html: "there isn't any action to take inside the cluster" |
| C4 | IRSA: the `eks.amazonaws.com/role-arn` annotation; the webhook injects `AWS_ROLE_ARN` and `AWS_WEB_IDENTITY_TOKEN_FILE`; the kubelet refreshes the token. AWS recommends Pod Identity where possible. | VERIFIED | https://docs.aws.amazon.com/eks/latest/userguide/associate-service-account-role.html; service-accounts page: "We recommend using EKS Pod Identities" |
| C5 | The SDK caches credentials and refreshes them near expiry; clients from one `SdkConfig` share the cache. | VERIFIED | credproviders page: "attempts to refresh them during another request when they are close to expiring" |
| C6 | AWS's IAM guidance is temporary credentials through roles for workloads, not long-term access keys. | VERIFIED | https://docs.aws.amazon.com/IAM/latest/UserGuide/best-practices.html: "relying on temporary credentials instead of creating long-term credentials" |
| C7 | SigV4 signs Bedrock InvokeModel with service name `bedrock`. | VERIFIED | Anthropic's SDK Bedrock clients sign with `service_name="bedrock"` (anthropic-sdk-python, bedrock-sdk TS `core/auth.ts`); IAM action prefix `bedrock:` (A20) |
| C8 | `aws-sigv4` 1.6.6 (locked) signs a request in headers (`SignatureLocation::Headers`); `aws-common` already uses it to presign (`iam.rs:11`). | VERIFIED | https://docs.rs/aws-sigv4/latest/aws_sigv4/http_request/enum.SignatureLocation.html; `Cargo.lock` |
| C9 | `aws_common::endpoint_problem` allows https to any host, http only to loopback or a single-label host; the Bedrock client narrows http further to loopback, `localhost` and `*.localhost` (BR-14). | VERIFIED | `crates/adapters/aws-common/src/lib.rs:49` (our code) |

## E. LiteLLM model list and naming

Short keys: LL-BR = https://docs.litellm.ai/docs/providers/bedrock; LL-JSON =
https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json (downloaded 2026-12-20,
last changed 2026-12-20T05:47:18Z, 6,162,834 bytes); AISDK = https://ai-sdk.dev/providers/ai-sdk-providers/amazon-bedrock.

| # | Fact | Status | Source |
|---|---|---|---|
| E1 | LiteLLM names Bedrock models `bedrock/<model-id>`, profile ids included (`bedrock/us.anthropic.claude-sonnet-5`). | VERIFIED | LL-BR |
| E2 | LiteLLM takes context windows from its own model list, not from AWS. | VERIFIED | LL-BR |
| E3 | The Vercel AI SDK's `amazon-bedrock` provider uses Converse; its `bedrockAnthropic` uses "Bedrock's native InvokeModel API". | VERIFIED | AISDK |
| E4 | The list keys entries by the exact Bedrock id, profile prefix included (`global.anthropic.claude-opus-5-5`, `us.meta.llama4-maverick-17b-instruct-v1:0`, `amazon.nova-pro-v1:0`). | VERIFIED | LL-JSON |
| E5 | It has about 1,340 Bedrock chat entries (`litellm_provider` `bedrock`, `bedrock_converse` or `bedrock_mantle`, `mode` `chat`), each with `max_input_tokens`, `max_output_tokens`, per-token prices and `supports_function_calling`; 35 old or provisioned entries lack limits or prices. | VERIFIED | LL-JSON |
| E6 | Geo profile prices are 10% above global ones (`us.anthropic.claude-opus-5-5` input 4.4e-06 against 4e-06), as AWS charges. | VERIFIED | LL-JSON; A13 |
| E7 | The repository outside `litellm/enterprise/` is MIT-licensed. | VERIFIED | https://github.com/BerriAI/litellm/blob/main/LICENSE |
| E8 | Some newest models were not found under the ids tried (Grok 4.7, GLM 5.4), and some rates look wrong (Haiku 5.5 at 1e-07 input); the list is community-maintained and not checked against AWS. | VERIFIED | LL-JSON |
| E9 | The `anthropic` entries carry the same rates as OpenRouter's `anthropic/` entries for all 18 models compared (input, output, cache write, cache read); only Opus 4.1 is missing, which the catalog does not offer. | VERIFIED | LL-JSON; https://openrouter.ai/api/v1/models (both read 2026-12-20) |
| E10 | Haiku 5.5's long-prompt rates are `*_above_100k_tokens` fields (input 5e-07, output 2.5e-06), matching OpenRouter's `overrides` at `min_prompt_tokens` 100000; `*_batches` fields are batch rates. | VERIFIED | LL-JSON; OpenRouter list |
| E11 | The list has 6 OpenRouter chat entries; OpenRouter's own list has 479 models. | VERIFIED | LL-JSON; OpenRouter list |
| E12b | LiteLLM's rates are JSON numbers in US dollars per token, most in exponent form (`2e-07`, `1.5e-07`, `8.75e-09`); today's price parser (`crates/shared/src/prices/feed.rs` `nanos`) reads decimal strings only. Haiku 5.5 entries also carry `cache_creation_input_token_cost_above_1hr_above_100k_tokens`. | VERIFIED | LL-JSON, read 2026-12-21 |
| E12c | LiteLLM prices in-region Bedrock calls under `bedrock/<region>/<id>` (562 keys); most differ from the plain key, which matches us-east-1: `deepseek.v3.2` 6.2e-07 input, `bedrock/eu-north-1/deepseek.v3.2` 7.4e-07. A few models are keyed only `bedrock/<id>` (`bedrock/moonshotai.kimi-k2-thinking`, 262,144 window); 7 chat entries carry only one base rate (`twelvelabs.pegasus-1-2-v1:0`); one Bedrock entry is keyed `claude-sonnet-4-5-20250929-v1:0`, with no `anthropic.`. | VERIFIED | LL-JSON, read 2026-12-21 |
| E12d | OpenRouter's `GET https://openrouter.ai/api/v1/models` answers 200 with the full list and no API key (about 960 KB). | VERIFIED | no-model probe, 2026-12-21 |
| E12 | LiteLLM's list carries `supports_anthropic_compaction: true` on the `anthropic` entries of Fable 5, 5.1, 5.2, Mythos 5, 5.1, 5.2 and Preview, Opus 5.5, 5, 4.8, 4.7, 4.6, Sonnet 5.5, 5, 4.6 and Haiku 5.5, and not on Opus 4.5, Sonnet 4.5 or Haiku 4.5. Bedrock runtime entries (`global.anthropic.claude-opus-5-5`) do not carry the flag; only `bedrock/claude_platform/*` entries do. | VERIFIED | LL-JSON, read 2026-12-20 |
| E13 | LiteLLM's `get_llm_provider` takes the provider from the id's prefix ("model.split(\"/\", 1)[0]"), and each provider's chat config subclasses `BaseConfig`, whose abstract `transform_request` and `transform_response` hold the provider's body and reply mapping. | VERIFIED | https://github.com/BerriAI/litellm/blob/main/litellm/litellm_core_utils/get_llm_provider_logic.py; https://github.com/BerriAI/litellm/blob/main/litellm/llms/base_llm/chat/transformation.py ("class BaseConfig(ABC):") |
| E14 | The Vercel AI SDK's `createProviderRegistry` resolves ids "in the format providerId:modelId" to the registered provider (`registry.languageModel('openai:...')`). | VERIFIED | https://ai-sdk.dev/docs/reference/ai-sdk-core/provider-registry |

## F. Amazon Bedrock, Converse for other vendors' models

Short keys: AWS-EP = https://docs.aws.amazon.com/bedrock/latest/userguide/endpoints.html; AWS-CV =
https://docs.aws.amazon.com/bedrock/latest/userguide/conversation-inference.html; AWS-CVAPI =
https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_Converse.html; AWS-MATRIX =
https://docs.aws.amazon.com/bedrock/latest/userguide/models-api-compatibility.html; AWS-TOOLS =
https://docs.aws.amazon.com/bedrock/latest/userguide/tool-use-client-side.html.

| # | Fact | Status | Source |
|---|---|---|---|
| F1 | Converse is on bedrock-runtime only and works with every Bedrock model that supports messages. | VERIFIED | AWS-CV |
| F2 | Cross-region profiles work on bedrock-runtime, not on bedrock-mantle; mantle is "only" for a model or capability runtime lacks. | VERIFIED | AWS-EP; https://docs.aws.amazon.com/bedrock/latest/userguide/inference-chat-completions.html |
| F3 | Chat Completions on runtime does not serve Nova, Llama, Cohere or older Mistral; Converse does. | VERIFIED | AWS-MATRIX |
| F4 | GPT-5.5, GPT-5.4, Grok 4.3 and Gemma 4 have no Converse and are on mantle only. | VERIFIED | AWS-MATRIX; https://docs.aws.amazon.com/bedrock/latest/userguide/models-endpoint-availability.html |
| F5 | Compaction is "not supported by the Converse API" and works with InvokeModel. | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/userguide/claude-messages-compaction.html |
| F6 | A model without tool use fails at request time ("This model doesn't support tool use."); tool support is per model card. | VERIFIED | AWS-TOOLS |
| F7 | No Bedrock API returns a call's cost or a model's context window. | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/userguide/cost-management.html; https://docs.aws.amazon.com/bedrock/latest/APIReference/API_GetFoundationModel.html |
| F8 | Request: `messages`, `system`, `inferenceConfig{maxTokens}`, `toolConfig{tools, toolChoice}`, `additionalModelRequestFields`; inference profile ids are valid `modelId`s. | VERIFIED | AWS-CVAPI |
| F9 | Unset `maxTokens` falls back to the model's default, often below its maximum. | VERIFIED | AWS-CV |
| F10 | Blocks: `text`, `toolUse{toolUseId, name, input}`, `toolResult{toolUseId, content, status}` (`status` is supported only by Amazon Nova and Anthropic Claude 3 and 4 models, per https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_ToolResultBlock.html, read 2026-12-21), `reasoningContent`, `cachePoint`. | VERIFIED | AWS-TOOLS; AWS-CV |
| F11 | `stopReason` is one of `end_turn`, `tool_use`, `max_tokens`, `stop_sequence`, `guardrail_intervened`, `content_filtered`, `malformed_model_output`, `malformed_tool_use`, `model_context_window_exceeded`. | VERIFIED | AWS-CVAPI |
| F12 | Usage has `inputTokens` (uncached only), `outputTokens`, `cacheReadInputTokens`, `cacheWriteInputTokens`. | VERIFIED | AWS-CVAPI; https://docs.aws.amazon.com/bedrock/latest/userguide/prompt-caching.html |
| F13 | Converse's errors are InvokeModel's: 400, 403, 404, 408, 424, 429, 500, 503. | VERIFIED | AWS-CVAPI; AWS-IM |
| F14 | One IAM action, `bedrock:InvokeModel`, allows both InvokeModel and Converse. | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/userguide/inference-prereq.html |
| F15 | Converse refuses a blank `text` block with `ValidationException`. | UNVERIFIED: reported by users, not probed; BR-98 avoids the case either way | AWS-CV |
| F16 | Converse `ToolSpecification`: `name` 1 to 64 characters, pattern `[a-zA-Z0-9_-]+`; `description` optional, minimum length 1. | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_ToolSpecification.html, read 2026-12-21 |


## S. AWS SDK for Rust, Bedrock runtime

| # | Fact | Status | Source |
|---|---|---|---|
| S1 | `aws-sdk-bedrockruntime` is at 1.161.0. | VERIFIED | https://docs.rs/aws-sdk-bedrockruntime/latest/aws_sdk_bedrockruntime/ |
| S2 | `invoke_model()` takes `model_id`, `body(Blob)`, `content_type` and `accept`; the body is JSON ("You must provide the body in JSON format"); the output's `body()` is the reply. | VERIFIED | https://docs.rs/aws-sdk-bedrockruntime/latest/aws_sdk_bedrockruntime/operation/invoke_model/builders/struct.InvokeModelFluentBuilder.html |
| S3 | `converse()` takes `model_id`, `messages`, `system`, `inference_config`, `tool_config`; `ToolInputSchema::Json(Document)`; the output has `output` (`ConverseOutput::Message`), `stop_reason` and `usage` (`TokenUsage`: `input_tokens`, `output_tokens`, `cache_read_input_tokens`, `cache_write_input_tokens`). | VERIFIED | https://docs.rs/aws-sdk-bedrockruntime/latest/aws_sdk_bedrockruntime/operation/converse/builders/struct.ConverseFluentBuilder.html; `.../types/struct.TokenUsage.html` |
| S4 | `aws_smithy_types::Document` has no conversion from or to `serde_json::Value`; its `From` impls cover strings, numbers, bools, vectors and maps. | VERIFIED | https://docs.rs/aws-smithy-types/1.10.0/aws_smithy_types/document/enum.Document.html |
| S5 | `RetryConfig::disabled()` "has retries disabled"; by default an operation retries a retryable failure twice. | VERIFIED | https://docs.rs/aws-smithy-types/1.10.0/aws_smithy_types/retry/struct.RetryConfig.html; the InvokeModel builder page |
| S6 | `TimeoutConfig` sets `connect_timeout`, `read_timeout`, `operation_timeout` and `operation_attempt_timeout`, and `TimeoutConfig::disabled()` turns them off. | VERIFIED | https://docs.rs/aws-smithy-types/1.10.0/aws_smithy_types/timeout/struct.TimeoutConfig.html |
| S7 | The SDK's default HTTP client sets no TCP keepalive; `aws-smithy-http-client` 1.6 exports `pool::ConnectionPool::builder().tcp_keepalive(Duration)` (default 30 seconds), and `pool::Client` implements `HttpClient`; the Bedrock config takes any client through `http_client(impl HttpClient)`. | VERIFIED | aws-smithy-http-client 1.6.1 `src/client/pool/builder.rs:50,129,241,447-476`, `pool/client.rs:91-122`; aws-smithy-runtime 1.17.1 `src/client/http.rs:91-118`; https://docs.rs/aws-sdk-bedrockruntime/latest/aws_sdk_bedrockruntime/config/struct.Builder.html |
| S8 | The Bedrock config takes `endpoint_url`. | VERIFIED | https://docs.rs/aws-sdk-bedrockruntime/latest/aws_sdk_bedrockruntime/config/struct.Builder.html |
| S9 | `SdkError::raw_response()` returns the raw response when there is one, and its `status()` is the HTTP status; `InvokeModelError` and `ConverseError` name `ThrottlingException`, `ModelTimeoutException`, `ServiceUnavailableException`, `ValidationException`, `AccessDeniedException` and others. | VERIFIED | https://docs.rs/aws-smithy-runtime-api/latest/aws_smithy_runtime_api/client/result/enum.SdkError.html; `.../operation/invoke_model/enum.InvokeModelError.html` |
| S10 | Both calls are `POST`: `/model/{modelId}/invoke` and `/model/{modelId}/converse`, signed for service `bedrock`. The id label is percent-encoded keeping only `A-Z a-z 0-9 - . _ ~` (`:` is `%3A`), and the signature encodes the path twice, so a client sends the path bytes as given. | VERIFIED | crate sources at aws-sdk-bedrockruntime 1.161.0, aws-smithy-runtime-api 1.23.0, aws-runtime 1.12.0, aws-smithy-http-client 1.6.1: `shape_invoke_model_input_input.rs:146`, `shape_converse_input_input.rs:241`, aws-smithy-schema 1.3.1 `binding.rs:346-372`, `operation/invoke_model.rs:283-287` |
| S11 | The SDK adds `user-agent`, `x-amz-user-agent`, `host`, `x-amz-date`, `authorization`, `x-amz-security-token` (temporary credentials), `content-type`, `content-length`, and unsigned `amz-sdk-invocation-id` and `amz-sdk-request`; no `x-amz-content-sha256`. The body is in memory and signed by its SHA-256. | VERIFIED | aws-sigv4 1.7.1 `canonical_request.rs:280-311`; aws-runtime 1.12.0 `auth/sigv4.rs:207-224`, `invocation_id.rs:119-129`, `request_info.rs:108-130` |
| S12 | With `AWS_BEARER_TOKEN_BEDROCK` set, the SDK switches to `Authorization: Bearer` with no SigV4. | VERIFIED | aws-sdk-bedrockruntime 1.161.0 `src/config.rs:1727-1745` |
| S13 | The SDK picks an error variant by the code in `x-amzn-errortype` or the body's `__type`, not by status; an unknown code is `Unhandled` (`code()`). The request id is `x-amzn-requestid`. The SDK reads `x-amz-retry-after` (milliseconds) only. | VERIFIED | aws-smithy-json 0.65.2 `protocol/error.rs:114-135`; aws-types 1.8.0 `request_id.rs:46-47`; aws-runtime 1.12.0 `retries/classifiers.rs:17-23` |
| S14 | A failure before a response (connection, timeout, credential lookup, signing, missing region) is `DispatchFailure`; a body read or 2xx parse failure is `ResponseError` with the raw response; a serialization failure is `ConstructionFailure`; `TimeoutError` comes only from SDK timeouts. | VERIFIED | aws-smithy-runtime-api 1.23.0 `src/client/orchestrator.rs:176-275`, `result.rs:462-468` |
| S15 | `TimeoutConfig::disabled()` also drops the SDK's default 3.1-second connect timeout. | VERIFIED | aws-smithy-runtime 1.17.1 `defaults.rs:57,429-447` |
| S16 | The default identity cache refreshes credentials 60 seconds before expiry, keeps serving the old ones with 60 to 600 seconds of backoff when a refresh fails, and drops them on `ExpiredToken`, so IRSA and Pod Identity rotate without a restart. | VERIFIED | aws-runtime 1.12.0 `static_stability.rs`, `static_stability/invalidation.rs:21-36` |
| S17 | The InvokeModel body and response are capped at 25,000,000 bytes; neither operation has request compression. | VERIFIED | https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_InvokeModel.html; bedrock-runtime-2023-09-30.json (github.com/aws/api-models-aws) |
| S18 | aws-config reads an endpoint from `AWS_ENDPOINT_URL`, a per-service `AWS_ENDPOINT_URL_<SERVICE>` and a profile's `endpoint_url` unless `AWS_IGNORE_CONFIGURED_ENDPOINT_URLS` is set (`default_provider/endpoint_url.rs`, `ignore_configured_endpoint_urls.rs`). | VERIFIED | aws-config 1.13.3 source, read 2026-12-21 |

## T. Bedrock responses and what agentd returns

Every response InvokeModel and Converse (unstreamed) can return, what the SDK surfaces, and what the Bedrock client
returns (D22, D23). Read 2026-12-20.

| # | Response | HTTP | SDK surfaces | agentd returns | A retry can succeed | Source |
|---|---|---|---|---|---|---|
| T1 | InvokeModel 200, Anthropic `stop_reason` `end_turn`, `tool_use`, `max_tokens`, `stop_sequence`, `refusal` | 200 | `Ok(InvokeModelOutput)`, body a JSON `Blob` | the Anthropic parser's reply, as on the direct API | n/a | https://docs.aws.amazon.com/bedrock/latest/userguide/model-parameters-anthropic-claude-messages-request-response.html |
| T2 | Converse 200, `stopReason` `end_turn`, `tool_use`, `max_tokens` | 200 | `Ok(ConverseOutput)`, `StopReason::{EndTurn,ToolUse,MaxTokens}` | the reply with that stop kind | n/a | https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_Converse.html |
| T3 | InvokeModel or Converse 200, `model_context_window_exceeded` | 200 | `Ok`, `stop_reason` in the body or `StopReason::ModelContextWindowExceeded` | the reply with stop kind `ContextFull`: the turn continues after a compaction (D31) | yes, after compacting | https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_Converse.html |
| T4 | Converse 200, `stopReason` `stop_sequence`, `guardrail_intervened`, `content_filtered`, or a new value | 200 | `Ok(ConverseOutput)`, the matching `StopReason` or `Unknown` | the reply, ending the turn; the value logged at INFO | no | https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_Converse.html; aws-sdk-bedrockruntime `types/_stop_reason.rs:53-72` |
| T4b | Converse 200, `stopReason` `malformed_model_output` or `malformed_tool_use` | 200 | `Ok(ConverseOutput)`, the matching `StopReason` | a retryable model error, `error.type=malformed_output`, one WARN line naming the value (BR-39, BR-67) | yes | https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_Converse.html |
| T5 | `ThrottlingException` | 429 | `ServiceError`, `ThrottlingException` | retryable | yes | https://docs.aws.amazon.com/bedrock/latest/userguide/troubleshooting-api-error-codes.html |
| T6 | `ModelNotReadyException` | 429 | `ServiceError`, `ModelNotReadyException` | retryable | yes | https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_InvokeModel.html |
| T7 | `ServiceQuotaExceededException` (InvokeModel only) | 400 | `ServiceError`, `ServiceQuotaExceededException` | retryable | later | https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_InvokeModel.html |
| T8 | `ModelTimeoutException` | 408 | `ServiceError`, `ModelTimeoutException` | retryable | likely (not stated) | https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_InvokeModel.html |
| T9 | `InternalServerException` | 500 | `ServiceError`, `InternalServerException` | retryable | yes | https://docs.aws.amazon.com/bedrock/latest/userguide/troubleshooting-api-error-codes.html |
| T10 | `ServiceUnavailableException` | 503 | `ServiceError`, `ServiceUnavailableException` | retryable | yes | https://docs.aws.amazon.com/bedrock/latest/userguide/troubleshooting-api-error-codes.html |
| T11 | `overloaded_error` | 529 | `ServiceError`, `Unhandled` | retryable, honouring `Retry-After` | yes | https://docs.aws.amazon.com/bedrock/latest/userguide/troubleshooting-api-error-codes.html |
| T12 | `ExpiredTokenException` | 403 | `ServiceError`, `Unhandled`; the SDK drops the cached credentials | retryable | yes, after refresh | https://docs.aws.amazon.com/bedrock/latest/APIReference/CommonErrors.html |
| T13 | `RequestTimeoutException` | 408 | `ServiceError`, `Unhandled` | retryable | yes | https://docs.aws.amazon.com/bedrock/latest/APIReference/CommonErrors.html |
| T14 | Clock skew (`RequestTimeTooSkewed`, `RequestExpired`, `RequestInTheFuture`) | 400 or 403 | `ServiceError`, `Unhandled`; the SDK learns the skew | retryable | yes | https://docs.aws.amazon.com/bedrock/latest/APIReference/CommonErrors.html |
| T15 | `AccessDeniedException` | 403 | `ServiceError`, `AccessDeniedException` | fatal | no (a pending Marketplace agreement clears in about 15 minutes) | https://docs.aws.amazon.com/bedrock/latest/userguide/troubleshooting-api-error-codes.html |
| T16 | `ResourceNotFoundException`, `FTUFormNotFilled` | 404 | `ServiceError`, `ResourceNotFoundException` or `Unhandled` | fatal | no | https://docs.aws.amazon.com/bedrock/latest/userguide/troubleshooting-api-error-codes.html |
| T17 | `ValidationException`, `MalformedHttpRequestException`, `RequestAbortedException` | 400 | `ServiceError`, `ValidationException` or `Unhandled` | fatal | no | https://docs.aws.amazon.com/bedrock/latest/APIReference/CommonErrors.html |
| T18 | `ModelErrorException` | 424 | `ServiceError`, `ModelErrorException` | fatal | not stated | https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_InvokeModel.html |
| T19 | `RequestEntityTooLargeException` | 413 | `ServiceError`, `Unhandled` | fatal | no | https://docs.aws.amazon.com/bedrock/latest/APIReference/CommonErrors.html |
| T20 | `UnrecognizedClientException`, `InvalidClientTokenId`, `InvalidSignatureException` (the signature does not match; clock skew has its own codes in T14), `NotAuthorized`, `OptInRequired` | 401, 403 or 400 | `ServiceError`, `Unhandled` | fatal | no | https://docs.aws.amazon.com/bedrock/latest/APIReference/CommonErrors.html |
| T21 | A non-2xx with no code (a proxy's page) | any | `ServiceError`, `Unhandled`, raw status kept | `ModelError::from_status` | by status | aws-smithy-runtime-api `result.rs:462-468` |
| T22 | Connection, TLS or reset before a response | none | `DispatchFailure` (io) | retryable | yes | aws-smithy-runtime-api `orchestrator.rs:176-275` |
| T23 | The 3.1-second connect timeout (the SDK sets no attempt timeout; the loop's 600-second deadline cancels the call, BR-90) | none | `DispatchFailure` (timeout); `TimeoutError` comes only from an operation or attempt timeout, which agentd does not set (aws-smithy-runtime `client/timeout.rs`) | retryable | yes | aws-smithy-runtime-api `orchestrator.rs:176-275` |
| T24 | Credential lookup failure | none | `DispatchFailure` (other) | retryable (BR-15) | when the provider recovers | same |
| T25 | Body read failure | 2xx | `ResponseError` | retryable | yes | same |
| T26 | A 2xx that does not parse | 2xx | Converse: `ResponseError`; InvokeModel: `Ok`, since the SDK returns the body as a Blob (S2) and agentd's own parse fails | retryable, as the Anthropic provider treats an unparsable body today (D38) | yes | same |
| T27 | Bad input before sending | none | `ConstructionFailure` | fatal | no | same |

## O. OpenTelemetry GenAI conventions

Read 2026-12-20. The opentelemetry.io GenAI pages now say the conventions moved to the
`open-telemetry/semantic-conventions-genai` repository; status Development.

| # | Fact | Status | Source |
|---|---|---|---|
| O1 | A model call is a `gen_ai.client.inference` span, kind `CLIENT`, named `{gen_ai.operation.name} {gen_ai.request.model}`; a chat call's operation is `chat`. | VERIFIED | https://raw.githubusercontent.com/open-telemetry/semantic-conventions-genai/main/docs/gen-ai/client-inference.md |
| O2 | `gen_ai.provider.name` is required: `aws.bedrock` for Bedrock, `anthropic` for Anthropic. | VERIFIED | https://raw.githubusercontent.com/open-telemetry/semantic-conventions-genai/main/docs/aws/README.md; https://raw.githubusercontent.com/open-telemetry/semantic-conventions-genai/main/docs/anthropic/README.md |
| O3 | For Anthropic, `gen_ai.usage.input_tokens` is input plus cache read plus cache creation tokens; `error.type` is set when the call failed. | VERIFIED | https://raw.githubusercontent.com/open-telemetry/semantic-conventions-genai/main/docs/anthropic/README.md |
| O4 | `gen_ai.client.inference.duration` is a histogram in seconds with buckets 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 10, 30, 60; token usage is the counters `gen_ai.client.inference.usage.input_tokens` and `.output_tokens` with `gen_ai.token.modality`. | VERIFIED | https://raw.githubusercontent.com/open-telemetry/semantic-conventions-genai/main/docs/gen-ai/registry/metrics/gen_ai.client.inference.duration.md; `.../gen_ai.client.inference.usage.input_tokens.md` |
| O5 | Instrumentations should not capture message content by default (`NO_CONTENT`); content attributes are opt-in. | VERIFIED | https://raw.githubusercontent.com/open-telemetry/semantic-conventions-genai/main/docs/gen-ai/client-inference.md |

## R. Our own code (reuse audit)

| # | Fact | Status | Evidence |
|---|---|---|---|
| R1 | Model ids are checked against the catalog of `claude-*` ids plus `AGENTD_MODELS`; no id rewriting at create. | VERIFIED | `shared/src/limits/models.rs:7,30`; `resources/agents/src/types/validate.rs:133` |
| R1b | Every replica, whatever its role, starts the price feed (`api/src/main.rs:61`), which installs the list in a process-wide `RwLock` (`shared/src/prices.rs:16`). Today the feed's default is OpenRouter's `/models` list and its parser reads that list's `data` format; once the default is LiteLLM's list (D16), the replicas that validate agents hold LiteLLM's list after a successful read. HTTPS egress is open to every role (`deploy/helm/agentd/values.yaml:105`). | VERIFIED | code at origin/main |
| R2 | The account-wide budget is keyed by provider name, not by a key; there is no `agentd model-key` command (the comment at `router.rs:28` is stale). | VERIFIED | `signals-valkey/src/budget.rs:51`; `api/src/main.rs:27` |
| R3 | Model calls are unstreamed, capped at 16,000 output tokens unless set, with a 600-second HTTP timeout. | VERIFIED | `engine/src/model/mod.rs:169`; `router.rs:78` |
| R4 | An adapter crate may implement an engine port: `signals-valkey` depends on `engine` for `ValkeyBudget`. | VERIFIED | `crates/adapters/signals-valkey/Cargo.toml:11` |
| R5 | Anthropic's list prices are read from OpenRouter's public model list at start and once a day (`AGENTD_MODEL_PRICES_URL`, 30 s timeout, 16 MiB cap); limits come from each provider's models API. | VERIFIED | `engine/src/model/price_feed.rs:10-14`; `api/src/main.rs:61`; `api/src/config.rs:77`; `shared/src/prices/feed.rs:1` |
| R6 | `Provider::of` reads only the id; step, compaction and retry call it (`engine/src/worker/step.rs:101`, `engine/src/worker/compact.rs:114,135`, `engine/src/model/retry.rs:39`). | VERIFIED | `engine/src/model/router.rs:21` |
