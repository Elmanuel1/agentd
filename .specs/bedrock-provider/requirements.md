# Requirements: Bedrock provider

**Date:** 2026-12-20
**Format:** EARS (Easy Approach to Requirements Syntax). Each requirement uses one pattern:

| Pattern | Template |
|---|---|
| Ubiquitous | The `<system>` shall `<response>`. |
| Event-driven | When `<trigger>`, the `<system>` shall `<response>`. |
| State-driven | While `<state>`, the `<system>` shall `<response>`. |
| Unwanted behaviour | If `<condition>`, then the `<system>` shall `<response>`. |

**Systems:** *agentd* (the binary at start-up and its configuration), *the loop* (agentd's loop workers on a `loop`
or `all` replica), *the Bedrock client* (the new `model-bedrock` adapter), *the model list* (the LiteLLM list as
agentd holds it).

**Terms:**
- **Bedrock id:** the part of a `bedrock/` model id after the prefix (`global.anthropic.claude-opus-5-5`).
- **Anthropic model:** a Bedrock id where `anthropic.` starts it or follows its first `.`.
- **Default chain:** the AWS SDK for Rust's default credentials chain, as `aws_common::sdk_config` loads it.

**Build order:** this spec PR, then one agentd code PR of ordered commits.

Test scenarios: [test-scenarios.md](test-scenarios.md) prove every requirement here.

Source decisions: [decisions.md](decisions.md). Evidence: [dependencies.md](dependencies.md). The decision record:
[ADR 0001](adr/0001-bedrock-provider.md).

## Routing (D1 to D4, D16b, D24)

| ID | Requirement |
|---|---|
| BR-1 | When a model call names an id that starts with `bedrock/`, the loop shall send it to Amazon Bedrock with the Bedrock id unchanged. |
| BR-2 | When a model call names an id with no `/`, the loop shall send it to the Anthropic API. |
| BR-3 | When a model call names an id that starts with `openrouter/`, the loop shall send it to the OpenAI-compatible provider with the rest of the id unchanged. |
| BR-4 | While `AGENTD_BEDROCK_REGION` is unset or empty, agentd shall build no Bedrock client. |
| BR-5 | If `AGENTD_BEDROCK_REGION` is set and `AGENTD_MODEL_PRICES_URL` is empty, then agentd shall refuse to start with an error that names both variables. |
| BR-6 | The loop shall count a Bedrock call in the account-wide budget and the `provider` metric label as `bedrock`. |

## Model catalog (D2, D4, D4a, D4b, D29)

| ID | Requirement |
|---|---|
| BR-43 | When an agent or session names a model id, agentd shall accept it only if it is an id without `/` that LiteLLM's list has as an `anthropic` chat entry and whose model is Claude 4.5 or later, an `openrouter/` id whose rest is in the OpenAI-compatible provider's `/models` list, or a `bedrock/` id whose model part does not start with `claude` unless it is an Anthropic model, and whose Bedrock id holds no `/` and is a `bedrock*` chat entry in LiteLLM's list, or has a regional entry (BR-20), with a `max_input_tokens`, an Anthropic one only when its Anthropic name is Claude 4.5 or later. Claude 4.5 or later is an Anthropic name of the form `claude-<family>-<major>[-<minor>][-<YYYYMMDD>]`, where an 8-digit last part is a date and not a minor version, whose (major, minor or 0) is at least (4, 5); a name of any other form is refused. |
| BR-44 | If a named model id is not accepted, then agentd shall answer 400 with `` `model.id`: model "<id>": model is not supported ``. |
| BR-45 | Every replica shall read the OpenAI-compatible provider's `/models` list at `AGENTD_MODEL_BASE_URL` at start and once a day, without a key (OpenRouter's list is public, dependencies E12d; a gateway at that URL must serve its list without one), keeping the last list read when a read fails and reading again as BR-53 says. |
| BR-46 | While LiteLLM's list has not yet been read, or while `AGENTD_MODEL_PRICES_URL` is empty, agentd shall accept ids without `/` and `bedrock/` ids that pass BR-43's Claude 4.5 or later rule (an id without `/` must be a Claude name; a `bedrock/` id is checked when its Bedrock id names an Anthropic model, and BR-43's other `bedrock/` rules hold: no `/` in the Bedrock id, and a model part starting with `claude` only for an Anthropic model); while the OpenAI-compatible provider's list has not yet been read, it shall accept `openrouter/` ids. |
| BR-48 | If a named model id has a `/` and starts with neither `bedrock/` nor `openrouter/`, then agentd shall refuse it as not supported. |
| BR-49 | agentd shall start with any combination of `AGENTD_ANTHROPIC_API_KEY`, `AGENTD_OPENROUTER_API_KEY` and `AGENTD_BEDROCK_REGION` set, none included. |
| BR-50 | If a step names a model whose route's setting is unset on that replica, then the loop shall fail the step with a fatal model error naming the provider and the model. |
| BR-51 | The model catalog shall read no provider key or AWS credential; on every replica role it shall read `AGENTD_BEDROCK_REGION`, which is not a secret, to pick each id's regional entry (BR-20). |

## Which API (D6 to D8, D13)

| ID | Requirement |
|---|---|
| BR-7 | When a call names an Anthropic model, the Bedrock client shall call InvokeModel (`POST /model/{id}/invoke`). |
| BR-8 | When a call names any other Bedrock id, the Bedrock client shall call Converse (`POST /model/{id}/converse`). |
| BR-9 | The Bedrock client shall pass the Bedrock id to the SDK as `model_id`, unchanged. |

## Credentials and connection (D9 to D12, D14, D33, D35)

| ID | Requirement |
|---|---|
| BR-10 | The Bedrock client shall send each request through `aws-sdk-bedrockruntime`, signed with credentials from the default chain. |
| BR-11 | While `AGENTD_BEDROCK_ROLE_ARN` is set, the Bedrock client shall sign as that role, assumed with the default chain's credentials. |
| BR-12 | The Bedrock client shall call the region `AGENTD_BEDROCK_REGION` names, for its requests, their signing and the role's STS calls, whatever `AWS_REGION`, `AWS_DEFAULT_REGION` or the profile says. |
| BR-13 | While `AGENTD_BEDROCK_ENDPOINT` is set, the Bedrock client shall call that base URL instead of `https://bedrock-runtime.<region>.amazonaws.com`. |
| BR-14 | If `AGENTD_BEDROCK_ENDPOINT` fails `aws_common::endpoint_problem`, or is `http://` to a host other than a loopback address (`127.0.0.0/8`, `::1`), `localhost` or a `*.localhost` name, then agentd shall refuse to start with an error that names the variable and the problem. |
| BR-56 | If `AGENTD_BEDROCK_ROLE_ARN` or `AGENTD_BEDROCK_ENDPOINT` is set to a non-empty value while `AGENTD_BEDROCK_REGION` is unset or empty, then agentd shall refuse to start with an error that names the variable. |
| BR-95 | While a replica runs no loop, agentd shall check the `AGENTD_BEDROCK_*` settings as at any start, but shall build no Bedrock client, resolve no credentials and log no Bedrock start or bearer-token line. |
| BR-96 | The model list shall read each LiteLLM rate as a JSON number, exponent form included, rounded half up to the nearest billionth of a dollar per token as today's prices are; if an entry's rate does not parse, then the model list shall keep the entry's limits and leave the entry unpriced. |
| BR-97 | When a call to an Anthropic model whose compaction is the handoff prompt carries a compaction block, the Anthropic body, on the Anthropic API and on InvokeModel, shall send the block's content as user text, with no compaction beta. |
| BR-98 | When the Bedrock client builds a Converse request, it shall leave out a `text` block that is empty or only whitespace, and send an empty tool output as `toolResult` text `(no output)`; the Anthropic body (InvokeModel and the Anthropic API) sends an empty tool output as `(no output)` too, since the Messages API refuses an empty text block. |
| BR-99 | When a compaction falls inside a reply continued across a `max_tokens` or context-full stop, the loop shall keep the text written before the cut as part of the reply, so a delegate's result and a grader's grade read the whole reply. |
| BR-100 | If a thread is still over 80% right after a compaction that left a checkpoint, then the loop shall call the turn without compacting again. |
| BR-101 | The Bedrock client shall take its endpoint only from `AGENTD_BEDROCK_ENDPOINT` or the region, and shall not take one from `AWS_ENDPOINT_URL`, `AWS_ENDPOINT_URL_BEDROCK_RUNTIME` or a profile's `endpoint_url`, for its Bedrock calls and its role's STS calls alike, so STS goes to `sts.<region>.amazonaws.com`. |
| BR-102 | If STS refuses to assume `AGENTD_BEDROCK_ROLE_ARN` with `AccessDenied`, `RegionDisabledException`, `InvalidClientTokenId`, `ExpiredTokenException` or `MalformedPolicyDocument`, then the Bedrock client shall log each failed attempt at ERROR with STS's error code and message, the attempt staying retryable, and the start line shall name the source `assume_role_failed`; any other STS failure (a throttle, a 5xx, a timeout, an unreachable STS, no base credentials) is a WARN line, retryable, with `error.type=DispatchFailure`, and the start line names the base source with `role=unresolved`. |
| BR-103 | While the model list URL is not empty (`AGENTD_MODEL_PRICES_URL`, or BR-18's default when it is unset) and a replica's first LiteLLM read has neither finished nor failed, which takes at most BR-21's 30 seconds, the loop shall claim no step and the API shall hold a budgeted session create until it does. |
| BR-104 | When the OpenAI-compatible client sends a thread that holds a compaction block, it shall send the block's content as user text. |
| BR-105 | If Bedrock answers `ValidationException` to a turn call that sent a compaction block as a block, then the Bedrock client shall send that call again once with the block's content as user text and no compaction beta. |
| BR-106 | If `AGENTD_BEDROCK_REGION` is set and does not match the AWS region form `^[a-z]{2}(-[a-z]+)+-[0-9]+$` (`us-east-1`, `us-gov-west-1`), then agentd shall refuse to start and name the variable. |
| BR-107 | CI and the conformance suite shall name the scripted mock model `openrouter/mock/scripted`, which the catalog accepts from the mock's own `/models` list (BR-45), and `AGENTD_MODELS` shall be gone from `ci.yml`, `docker/docker-compose.yml`, `docker/.env.example`, `README.md` and `conformance/README.md`; `conformance/python/test_runtime.py` shall use `openrouter/mock/scripted`; CI shall set `AGENTD_MODEL_PRICES_URL` to a pinned LiteLLM-format copy, `conformance/fixtures/model-prices.json`, served by `conformance/mock_model.py`, and the Rust tests that price a budgeted model shall install the same file, so no test reads LiteLLM's live list; and `conformance/demo/run_demo.py` and `conformance/demo/README.md` shall name `openrouter/openai/gpt-6-luna`. |
| BR-57 | The Bedrock client shall sign every request with SigV4, also while `AWS_BEARER_TOKEN_BEDROCK` is set. |
| BR-58 | The Bedrock client's `Debug` output shall show only its region and endpoint, and no `Debug` output or log line of it shall hold a credential, session token or signature. |
| BR-15 | If the default chain yields no credentials for a call, then the Bedrock client shall return a retryable model error. |
| BR-16 | The Bedrock client shall send through the SDK's pooled HTTP client (`aws-smithy-http-client` `pool::Client`) with TCP keepalive on at its 30-second default. |
| BR-17 | The Bedrock client shall set no attempt or operation timeout of its own, so the loop's 600-second deadline alone bounds each call. |
| BR-52 | The Bedrock client shall leave the SDK's own retries off, keep its 3.1-second connect timeout, and set no attempt or operation timeout. |

## Model list, limits, cost (D15 to D19)

| ID | Requirement |
|---|---|
| BR-18 | agentd shall read the model list from `AGENTD_MODEL_PRICES_URL` (unset: LiteLLM's `model_prices_and_context_window.json` on GitHub) at start and once a day. |
| BR-19 | While `AGENTD_MODEL_PRICES_URL` is empty, agentd shall read no model list. |
| BR-20 | The model list shall hold the entries whose `litellm_provider` is `anthropic`, and the entries whose `litellm_provider` starts with `bedrock` (not `bedrock_mantle`) whose `mode` is `chat` and whose key holds no `/`, keyed by their id, shall read a `bedrock/<id>` chat key (one `/`, after `bedrock`) as `<id>`'s plain entry when `<id>` has no key of its own, and shall keep the `bedrock/<AGENTD_BEDROCK_REGION>/<id>` chat entries for the deployment's region as that id's regional entry. |
| BR-21 | If a read of the model list fails, takes over 30 seconds, is over 16 MiB or holds no priced `anthropic` entry and no priced `bedrock*` chat entry (an operator's Bedrock-only copy is kept), then agentd shall keep the list last read and log one `WARN` naming the URL. |
| BR-53 | If a read of the model list fails, then agentd shall read it again after 1 minute, doubling the wait to at most 1 hour until a read succeeds, and read it once a day after a successful read. |
| BR-22 | The loop shall price an Anthropic API call at the `anthropic` entry of the id it requested, exactly as the catalog matched it. |
| BR-23 | When an Anthropic API call's input, cache-read and cache-write tokens together are over N thousand, the loop shall price it at its entry's `_above_<N>k_tokens` rates as BR-28 reads them, never the `_batches` ones. |
| BR-24 | The loop shall read the Anthropic API's limits from `GET /v1/models/{id}` and OpenRouter's from its `/models` list. |
| BR-25 | The Bedrock client shall report a model's context window and output maximum as the list's `max_input_tokens` and `max_output_tokens` for its Bedrock id, reading the id's regional entry (BR-20) first and its plain entry when there is none. |
| BR-26 | If the list has no context window for a Bedrock id, then the Bedrock client shall return a fatal model error naming the model, without calling Bedrock. |
| BR-82 | The loop shall read a Bedrock model's limits from the model list it holds when each step runs. |
| BR-27 | If no model list has been read yet, then the Bedrock client shall return a retryable model error for a limits request whose retry-after is the time left until the next scheduled read (BR-53), so a step on a Bedrock model retries past that read and its turn ends `retries_exhausted` when the step's retries run out. |
| BR-28 | The Bedrock client shall price each call at the list's per-token rates for the Bedrock id it requested, from the id's regional entry (BR-20) when there is one and its plain entry otherwise, reading only `input_cost_per_token`, `output_cost_per_token`, `cache_creation_input_token_cost` and `cache_read_input_token_cost`, each with an optional `_above_<N>k_tokens` suffix and nothing after it; when its input, cache-read and cache-write tokens together are over N×1000 for one or more such tiers, it shall use the tier with the highest N, take a rate that tier lacks from the base rates, treat an entry missing a base `input_cost_per_token` or `output_cost_per_token` as unpriced, and price a missing cache rate at the input rate of the same tier. |
| BR-29 | If a budgeted session's agent names a `bedrock/` id the list does not price, then agentd shall refuse the session as it refuses an unpriced Anthropic model. |
| BR-80 | If a budgeted session's step, its compaction call included, names an Anthropic API id or a `bedrock/` id while the replica's model list has not been read, then the loop shall not call the model and shall fail that attempt with a retryable model error whose retry-after is the time left until the replica's next scheduled read (BR-53), so the retries outlast that read, an attempt after the list installs calls the model, and a turn whose retries or 600-second deadline run out first ends `retries_exhausted`; if the list has been read and does not price that id, a fatal model error naming the model. |
| BR-70 | If a budgeted session's agent names an Anthropic API id while the model list has not been read, is off, or does not price that id, then agentd shall refuse the session as unpriced. |

## InvokeModel body and compaction (D6, D20, D21, D24, D31, D32)

| ID | Requirement |
|---|---|
| BR-30 | The Bedrock client shall send an Anthropic model the Anthropic provider's request body, built for its Anthropic name (BR-59), without `model` and `metadata`, with `anthropic_version: "bedrock-2023-05-31"`. |
| BR-31 | When a call to an Anthropic model whose compaction is the provider compaction asks for it or sends a compaction block as a compaction block (not as user text, BR-81, BR-97), the Bedrock client shall send `anthropic_beta: ["compact-2026-09-04"]` in the body. |
| BR-32 | When a thread on an Anthropic API model or a Bedrock Anthropic model compacts, the loop shall use the provider compaction if the model's `anthropic` entry in LiteLLM's list has `supports_anthropic_compaction`, and the handoff prompt otherwise. |
| BR-59 | The loop shall look up a Bedrock Anthropic model's compaction support under its Anthropic name: the Bedrock id without its profile prefix, `anthropic.` and its `-v<N>[:<M>]` suffix. |
| BR-33 | When a thread on any other model compacts, the loop shall use the handoff prompt. |
| BR-54 | When a thread on an Anthropic model compacts with the handoff prompt, the Anthropic body (direct API and Bedrock) shall send the handoff instructions as the last user message, with no `compaction` field and no compaction beta. |
| BR-55 | When a model reply stops with `model_context_window_exceeded`, on the Anthropic API, InvokeModel or Converse, the loop shall keep the reply's content, not end the turn, and compact the thread before the step's next call, whatever the size estimate. |
| BR-60 | If a reply stops with `model_context_window_exceeded` right after a compaction that left no checkpoint (including one that failed or was cut off by a crash, as today), then the loop shall fail the step with a fatal model error naming the model. |
| BR-78 | If a reply stops with `model_context_window_exceeded` and the thread has nothing a compaction can cut, or the previous model call was a compaction that left a checkpoint, then the loop shall fail the step with a fatal model error naming the model and log one WARN line. |
| BR-79 | When a reply stops with `model_context_window_exceeded`, the loop shall record the stop with the reply in the thread's log, and any worker that next steps the thread shall compact before calling the model. |
| BR-85 | When a reply stops with `model_context_window_exceeded`, the loop shall not run its tool calls. |
| BR-87 | When a reply stops with `model_context_window_exceeded`, the loop shall keep it as it keeps a reply cut at `max_tokens` (signed thinking and text, no tool calls), count it as a continuation, and end the call after the compaction with the continue prompt as the last user message. |
| BR-93 | If a reply stops with `model_context_window_exceeded` when the turn has made all the continuations `AGENTD_MAX_CONTINUATIONS` allows, then the loop shall stop the turn as it stops a `max_tokens` cut, with a session error and `retries_exhausted`, without compacting. |
| BR-88 | When a handoff compaction's reply holds text and is complete (not cut by `max_tokens` or `model_context_window_exceeded`, which BR-83 covers), the loop shall keep that text as the thread's checkpoint, on every route. |
| BR-94 | If Bedrock answers a provider compaction with `ValidationException`, or the Anthropic API answers one with 400 `invalid_request_error`, then the loop shall run that compaction again at once with the handoff prompt, counting one compaction with `mode=handoff`. |
| BR-83 | If a compaction call's reply stops with `max_tokens` or `model_context_window_exceeded`, then the loop shall keep no checkpoint from it and count it as a compaction that left no checkpoint. |
| BR-81 | When a handoff compaction's prompt holds a compaction block, the loop shall send the block's content as user text instead of the block, with no compaction beta, and the reply's text shall become the checkpoint when the reply is complete (a cut reply falls under BR-83). |
| BR-47 | While LiteLLM's list has not yet been read, or while `AGENTD_MODEL_PRICES_URL` is empty, the loop shall use the provider compaction for Anthropic API models. |
| BR-34 | The Bedrock client shall read an InvokeModel response as the Anthropic provider reads one: content blocks, stop reason and usage, cache tokens included, priced by the Bedrock id it requested, never the reply's `model`. |
| BR-86 | The Bedrock client shall read a missing usage count as 0, and return a fatal model error naming the model for a Converse output it does not know. |

## Converse body (D21, D22, D34)

| ID | Requirement |
|---|---|
| BR-35 | The Bedrock client shall send Converse the system prompt as one `text` block, each message's text, tool calls and tool results as `text`, `toolUse` and `toolResult` blocks, and a failed tool's result with `status: "error"` only when the Bedrock id names an Amazon Nova model (`amazon.nova` starts it or follows its first `.`, as in `us.amazon.nova-pro-v1:0`); for any other model it shall send no `status` and start the result's text with `Error: `. |
| BR-36 | The Bedrock client shall send Converse each tool as `toolConfig.tools[].toolSpec` with its name, description and `inputSchema.json`, leaving out an empty description (AWS requires at least one character, dependencies F16), and the tool's name unchanged, so a name Bedrock refuses (over 64 characters, or outside `[a-zA-Z0-9_-]`) ends the step with a fatal `ValidationException` as the Anthropic API's 400 does today, and always set `inferenceConfig.maxTokens`: the operator's cap or 16,000, lowered to the list's `max_output_tokens` when the entry has one, as today's limits do for every model. |
| BR-61 | The Bedrock client shall send Converse no effort setting and no thinking, redacted thinking or compaction block, and a cache point only to the models BR-108 and BR-109 name. |
| BR-108 | When the Bedrock id names an Amazon Nova model (BR-35) and the thread's previous model call went to the same Bedrock id and reported fewer than 20,000 input, cache-read and cache-write tokens together, the Bedrock client shall send Converse a `cachePoint` block of `type: "default"` with no `ttl` after the system `text` block when there is one, and one after the last message each of the thread's previous two calls to that id sent, when that message is in the request and that call did not compact; otherwise it shall send a Nova model no cache point. |
| BR-109 | When the Bedrock id names an Amazon Ergo model (`amazon.ergo` starts it or follows its first `.`, as in `global.amazon.ergo-1.0`), the Bedrock client shall send Converse a `cachePoint` block of `type: "default"` with no `ttl` after the system `text` block when there is one and after the last tool when it offers tools, and none in a message. |
| BR-37 | When a call to a Converse model compacts, the Bedrock client shall append the handoff prompt as a user message, merged into the last message by BR-76 when that message is the user's. |
| BR-76 | When the Bedrock client builds a Converse request, it shall first leave out a message with no blocks left (BR-98's blank text and thinking-only messages included), then merge consecutive messages of one role into one message, start the list with a user message (when the first message left is an assistant message, as after CP-11 drops the oldest calls, a user message with the text `(earlier messages omitted)` goes before it, so its `toolUse` blocks keep their `toolResult`), and send no `system` when the system prompt is empty. |
| BR-77 | If a Converse request carries `toolUse` or `toolResult` blocks and offers no tools, then the Bedrock client shall send those blocks as `text` blocks. |
| BR-89 | When a Converse request's thread holds a compaction block, the Bedrock client shall send the block's content as a user `text` block. |
| BR-38 | The Bedrock client shall read a Converse reply's `text` and `toolUse` blocks as content and its `reasoningContent` text as the reply's reasoning. |
| BR-39 | The Bedrock client shall map Converse's `stopReason` `end_turn`, `tool_use`, `max_tokens` and `model_context_window_exceeded` to their stop kinds, `malformed_tool_use` and `malformed_model_output` to a retryable model error, and any other value to the end of the turn, logging the value at INFO. |
| BR-40 | The Bedrock client shall read Converse usage from `inputTokens`, `outputTokens`, `cacheReadInputTokens` and `cacheWriteInputTokens`. |

## Errors (D23)

| ID | Requirement |
|---|---|
| BR-41 | If Bedrock answers `ThrottlingException`, `ModelNotReadyException`, `ServiceQuotaExceededException`, `ModelTimeoutException`, `InternalServerException`, `ServiceUnavailableException`, `ExpiredTokenException`, `RequestTimeoutException`, `overloaded_error`, `RequestTimeTooSkewed`, `RequestExpired` or `RequestInTheFuture`, or the SDK returns `DispatchFailure`, `TimeoutError`, a `ResponseError` whose body read failed, or a 2xx whose body does not parse (as the Anthropic provider treats one today), then the Bedrock client shall return a retryable model error, waiting the `x-amz-retry-after` milliseconds or the `retry-after` seconds when present, and the longer of the two when both are. |
| BR-42 | If Bedrock answers any other named error code, or the SDK returns `ConstructionFailure`, then the Bedrock client shall return a fatal model error that carries the status and Bedrock's message; an error with no code shall map through `ModelError::from_status` on its status, waiting as BR-41 says when it is retryable. |

## Logs (D36)

Each line is one structured event with the fields named; no field holds content.

| ID | Requirement |
|---|---|
| BR-62 | When the loop builds the Bedrock client, agentd shall log one INFO line with the region, the endpoint host (or `regional`), `auth=sigv4`, the credential source kind (environment, profile, web identity, container, instance), the role ARN assumed (or `none`), the TCP keepalive, SDK retries off, the 3.1-second connect timeout and attempt timeout `none`, naming the source `none` when the default chain yields no credentials, and agentd shall still start. |
| BR-92 | agentd shall spend at most 5 seconds resolving the credential source for the start line, naming it `none` when unresolved, without delaying readiness. |
| BR-63 | If `AWS_BEARER_TOKEN_BEDROCK` is set when the Bedrock client is built, then agentd shall log one WARN line saying it is ignored, without its value. |
| BR-64 | When a model list read succeeds, agentd shall log one INFO line with the URL host, the byte count and the number of `anthropic` and `bedrock` entries held; when one fails, the WARN line of BR-21 shall also name the failure kind and the time of the next read. |
| BR-65 | When a thread compacts, the loop shall log one INFO line with the session and thread ids, the model id, the Anthropic name looked up (Anthropic models), the `supports_anthropic_compaction` value, or `list not read` (also while `AGENTD_MODEL_PRICES_URL` is empty), the mode (`provider` or `handoff`) and the reason (`estimate` or `context_full`). |
| BR-66 | When a reply stops with `model_context_window_exceeded`, the loop shall log one INFO line with the session and thread ids, the model id and the API, and BR-60's failure shall log at WARN. |
| BR-67 | When a Bedrock call attempt fails, the Bedrock client shall log one line with the model id, the API, the error code or SDK error kind, the HTTP status when a response came back, `x-amzn-requestid` when the response carries one, Bedrock's error message whole as a structured field when the response has one, the class (`retryable` or `fatal`) and the wait used: ERROR for `AccessDeniedException`, `UnrecognizedClientException`, `InvalidClientTokenId`, `InvalidSignatureException`, `NotAuthorized`, `OptInRequired`, `FTUFormNotFilled` and an STS refusal to assume the role (BR-102), WARN for a retryable error, INFO for any other fatal error. |
| BR-68 | For each Bedrock call, the Bedrock client shall log at DEBUG the route, the API, the model id and the count of blocks of each kind sent and left out. |
| BR-69 | No log line, trace attribute or `Debug` output of the Bedrock client, the model list or compaction shall hold a prompt, message, system prompt, tool input or output, a credential, session token or signature. |

## Traces and metrics (D37)

| ID | Requirement |
|---|---|
| BR-71 | The loop shall trace each model call as a `CLIENT` span named `chat {model}` with `gen_ai.operation.name`, `gen_ai.provider.name` (`anthropic`, `aws.bedrock` or `openrouter`), `gen_ai.request.model`, `gen_ai.response.finish_reasons`, `gen_ai.usage.input_tokens` with cache tokens included, `gen_ai.usage.output_tokens`, and `error.type` when the call failed. |
| BR-72 | The loop shall record each model call in the histogram `gen_ai.client.inference.duration` (seconds, buckets 0.01 to 60 as the GenAI conventions give) and its tokens in the counters `gen_ai.client.inference.usage.input_tokens` and `gen_ai.client.inference.usage.output_tokens`, with `gen_ai.operation.name`, `gen_ai.provider.name`, `gen_ai.request.model`, `gen_ai.token.modality=text`, and `error.type` when it failed. |
| BR-73 | The loop shall count each compaction in `agentd.loop.compactions` with its `mode` (`provider` or `handoff`) and `reason` (`estimate` or `context_full`) as well as its outcome. |
| BR-74 | agentd shall export `agentd.model.list_age`, the seconds since the last successful read or, before the first, since the process started, and none for `litellm` while `AGENTD_MODEL_PRICES_URL` is empty, and count each read in `agentd.model.list_reads`, both by list (`litellm`, `openrouter`), the counter also by outcome. |
| BR-75 | No span, span event or metric attribute shall hold prompt, message, system prompt, tool or reply content. |
| BR-84 | The Bedrock client shall log one line per failed attempt, and the loop shall open one span and record one duration per model call, with `error.type` set to the last attempt's error code, or its SDK error kind when it has none, or `cancelled` when an interrupt dropped the call (no WARN line and no attempt-error count then); an error agentd raises itself sets `parse_error` (a reply body agentd parses itself that does not parse: InvokeModel's and the Anthropic API's; Converse's unparsable 2xx reports the SDK kind `ResponseError`), `assume_role_failed` (STS refused the role, BR-102), `malformed_output` (a Converse `malformed_*` stop or an output it cannot read) or `unpriced` (BR-80), and an Anthropic API or OpenRouter failure sets the HTTP status, or `transport` when there is no response, `gen_ai.request.model` set to the id sent to the provider, and `gen_ai.response.finish_reasons` set to the provider's raw stop value. |
| BR-90 | When the step's deadline cancels a model call attempt, the loop shall log one WARN line naming the model and the API, and set `error.type=timeout` on the call's span and duration record. |
| BR-91 | The loop shall count each failed model call attempt in `agentd.model.attempt_errors` by `gen_ai.provider.name`, `error.type` and class (`retryable`, `fatal`). |

## Deployment (D25 to D27)

The chart already serves per-role service account annotations (`serviceaccounts.yaml:12`) and `extraEgress`, so the
code PR changes no chart file. The IRSA and Pod Identity setup, the Pod Identity egress rule and the IAM policy are
documentation, listed under the code PR's `## Docs to reconcile`.

## Docs to reconcile

- The model docs: for a Bedrock model with no cache price in the list (Llama, Mistral, Qwen, DeepSeek, MiniMax, Gemma,
  Cohere, NVIDIA), point to `openrouter/<vendor>/<model>`, where cache support depends on the OpenRouter model: its
  `/api/v1/models` entry has a `pricing.input_cache_read` price when OpenRouter caches it, DeepSeek, Moonshot and Z.AI
  cache without breakpoints, Alibaba Qwen needs `cache_control` breakpoints, and OpenRouter keeps a thread on one
  provider after a cache hit (https://openrouter.ai/docs/features/prompt-caching, read 2026-12-21).

## Out of scope

- Bedrock API keys, bedrock-mantle, Chat Completions and Responses on Bedrock, and Claude Platform on AWS.
- Application inference profile ARNs as ids.
- Claude models before 4.5, on the Anthropic API or Bedrock: the Anthropic body serves 4.5 and later, as today's catalog does.
- A region in the model id, or more than one Bedrock region per deployment.
- Direct routes to OpenAI's, Google's and other vendors' own APIs: their models go through OpenRouter (D1a).
- Workload identity federation for the Anthropic and OpenRouter keys: its own change after Bedrock.
- Streaming, and embedding, image, video and speech models.
