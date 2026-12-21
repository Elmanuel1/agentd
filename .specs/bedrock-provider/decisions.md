# Bedrock provider: decisions

agentd's loop calls any chat model Amazon Bedrock serves when an agent names it as `bedrock/<Bedrock id>`. Anthropic
models go to Bedrock's InvokeModel API with agentd's Anthropic request body; every other vendor's model goes to
Bedrock's Converse API. Requests are signed with SigV4 from the AWS default credential chain, so static keys, IRSA
and EKS Pod Identity all work without code per option. Limits and prices come from LiteLLM's public
model list, which is also the price list for the Anthropic API ([ADR 0001](adr/0001-bedrock-provider.md)). Each row
names who decided and when.

## Routing

| # | Decision | Source |
|---|---|---|
| D1 | A model id that starts with `bedrock/` goes to Bedrock; the rest after the prefix is the Bedrock model id or inference profile id, unchanged (`bedrock/global.anthropic.claude-opus-5-5`, `bedrock/us.meta.llama4-maverick-17b-instruct-v1:0`). An id that starts with `openrouter/` goes to the OpenAI-compatible provider with the rest unchanged (`openrouter/openai/gpt-6-luna` is sent as `openai/gpt-6-luna`). An id with no provider prefix goes to the Anthropic API, as live names Anthropic models (`claude-opus-5-5`). Any other prefix is no provider's, so the catalog refuses it. Routing never guesses from a bare `/`. | User, 2026-12-20: "This is flaky. Didn't we agree to do openrouter/"; User, 2026-12-20: picked "Per-model prefix" over a deployment-wide switch. Id form as LiteLLM's `bedrock/<model-id>` (dependencies E1). |
| D1a | OpenAI, Google, xAI and other vendors' models are reached through OpenRouter (`openrouter/openai/gpt-6-luna`); agentd has no direct route to their own APIs. | User, 2026-12-20: "OpenAI route should go through openrouter" |
| D2 | agentd keeps no model list: `AGENTD_MODELS` and the built-in Anthropic ids (`ModelCatalog::default_catalog`) are removed. The catalog accepts an id without `/` that LiteLLM's list has as an `anthropic` chat entry, an `openrouter/` id whose rest is in the OpenAI-compatible provider's `/models` list (at `AGENTD_MODEL_BASE_URL`), and a `bedrock/` id whose Bedrock id is a `bedrock*` chat entry in LiteLLM's list. Any other id gets live's `model is not supported` error. The catalog reads only the lists, never a provider key or setting, so the replicas that serve the API hold no model secret. | User, 2026-12-20: "We don't need that list. The source of truth is the openrouter list and the litellm list"; User, 2026-12-20: "use the litellm as the authoritative list for it and remove any managed list"; least privilege (AWS Well-Architected SEC03-BP02): the keys and the Bedrock role stay on `loop` replicas |
| D3 | Bedrock serves every vendor's chat models, not only Anthropic's. | User, 2026-12-20: "what of other models too not anthropic". |
| D4 | The loop builds a Bedrock client when `AGENTD_BEDROCK_REGION` is set; no other switch. | Design, 2026-12-20: one setting; Bedrock model access is granted per region, so the operator names it. |
| D4a | Every replica reads both lists at start and once a day: LiteLLM's through the price feed (D16), the OpenAI-compatible provider's `/models` through a read with the same timeout, cap and keep-the-last-list rule. Before a provider's list is first read, or while `AGENTD_MODEL_PRICES_URL` is empty, the catalog accepts that provider's ids: the Anthropic API or Bedrock refuses an id it does not serve, and a model the list lacks fails its step (D17). | Design, 2026-12-20: a list that is slow at start must not refuse agents; the step check stays the backstop. |
| D4b | No provider setting is required. `AGENTD_ANTHROPIC_API_KEY`, `AGENTD_OPENROUTER_API_KEY` and `AGENTD_BEDROCK_REGION` each turn on one route in the loop, in any combination or none. A step on a model whose route is off fails as a fatal model error naming the provider and the model, as today (`engine/src/model/router.rs:96`). | User, 2026-12-20: "Remember none of those keys is required right"; the keys are optional today (`api/src/config/keys.rs:23`); least privilege keeps them off the API replicas (D2) |
| D5 | Names say "anthropic", never "claude": the provider is `bedrock`, the Anthropic-model path is "Anthropic models", the ADR is `0001-bedrock-provider`. | User, 2026-12-20: "anthropic not claude". |

## Which Bedrock API

| # | Decision | Source |
|---|---|---|
| D6 | An id whose model part is an Anthropic model (`anthropic.` starts it or follows its first `.`) goes to InvokeModel (`POST /model/{id}/invoke`) with the Anthropic request body. Signed thinking, cache breakpoints and, on the models Bedrock serves it for (D24), compaction keep working, as Anthropic's `AnthropicBedrock` client and the Vercel AI SDK's `bedrockAnthropic` do. | Design, 2026-12-20: compaction does not work through Converse (dependencies F5); InvokeModel is Claude Code's default (B2). |
| D7 | Every other id goes to Converse (`POST /model/{id}/converse`), unstreamed: the one Bedrock API that serves nearly every chat model with tool calls and accepts cross-region profile ids. Not bedrock-mantle (no cross-region profiles; AWS calls it a compatibility option) and not Chat Completions on bedrock-runtime (it does not serve Nova, Llama, Cohere or older Mistral). | Design, 2026-12-20, as the Vercel AI SDK's `amazon-bedrock` provider (dependencies F1, F2, F3, E3) |
| D8 | A model Bedrock serves only on mantle (GPT-5.5, GPT-5.4, Grok 4.3, Gemma 4) or one without tool calls fails its step with Bedrock's own error, as any fatal model error does. | Design, 2026-12-20 (dependencies F4, F6) |

## Transport and auth

| # | Decision | Source |
|---|---|---|
| D9 | Credentials come from `aws_common::sdk_config`, the AWS default chain: environment keys, shared profile, web identity (IRSA), container credentials (EKS Pod Identity, ECS), IMDSv2. `AGENTD_BEDROCK_ROLE_ARN`, when set, is assumed on top. No per-option code. | User asked for all three (2026-12-20, "option of irsa/pod identity or aws creds"); the chain covers them (dependencies C1 to C5). |
| D10 | Each request is signed with SigV4 for service `bedrock` in headers, by a new `aws_common` function beside the existing presign. Bedrock API keys (bearer tokens) are not supported. | Design, 2026-12-20: least privilege; AWS ranks bearer tokens last (dependencies C6, A11). |
| D11 | Region: `AGENTD_BEDROCK_REGION` (D4). The id's own profile prefix (`us.`, `eu.`, `global.`) picks where Bedrock routes it. | Design, 2026-12-20 (dependencies A5) |
| D12 | `AGENTD_BEDROCK_ENDPOINT` overrides the base URL (a VPC endpoint DNS name or a gateway), checked by `aws_common::endpoint_problem` and, for Bedrock, also refused when it is `http://` to anything but a loopback address or `localhost`: requests carry prompts, signatures and session tokens, so a single-label host on plain HTTP is not accepted. A bad value refuses to start. | Design, 2026-12-20: the pattern of `AGENTD_SECRETS_ENDPOINT` (dependencies C9), narrowed by security T1 (TLS for credentials in transit); CodeRabbit review on PR 138 |
| D13 | The id goes into the path percent-encoded, keeping `:`, as Anthropic's SDK encodes it. | Design, 2026-12-20 (dependencies A7) |
| D14 | The Bedrock client keeps TCP keepalive on with a 60-second idle time, below the 350-second idle limit of NAT gateways and VPC endpoints, so a long unstreamed call is not dropped; the Linux default of 7,200 seconds would be too late. | Design, 2026-12-20 (dependencies A19) |

## Limits and prices

| # | Decision | Source |
|---|---|---|
| D15 | Each Bedrock model's context window, output maximum and per-token prices come from LiteLLM's model list (`model_prices_and_context_window.json`), keyed by the exact Bedrock id: `max_input_tokens`, `max_output_tokens`, `input_cost_per_token`, `output_cost_per_token`, `cache_creation_input_token_cost`, `cache_read_input_token_cost`. Only chat entries whose `litellm_provider` starts with `bedrock` are read. | User, 2026-12-20: "use the litellm list". Fit checked on 2026-12-20 (dependencies E4 to E7). |
| D16 | One list serves both providers: `AGENTD_MODEL_PRICES_URL` names the list, read at start and once a day (30-second timeout, 16 MiB cap; the list is about 6 MB), and its default is `https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json`. The parser reads LiteLLM's format: entries whose `litellm_provider` is `anthropic` price the Anthropic API by their id, and `bedrock*` chat entries give Bedrock limits and prices. An `_above_<N>k_tokens` rate (not `_batches`) is the rate for a prompt over N thousand tokens, as OpenRouter's `overrides` are. Empty turns the read off. A read that fails, is over 16 MiB or prices no Anthropic model keeps the list last read and logs one `WARN` naming the URL; a list in OpenRouter's format prices no Anthropic model, so it is treated the same way. The built-in Anthropic price table (`shared/src/prices.rs:61`) is removed: before any list is read no model is priced, so a budgeted session is refused until the first read, as one on any unpriced model is. | User, 2026-12-20: "same pr" (move Anthropic prices to LiteLLM in this PR). The two lists agree on all 18 Anthropic models compared (dependencies E9, E10). User, 2026-12-20: "use the litellm as the authoritative list for it and remove any managed list". |
| D16a | The Anthropic API's limits are read from its own models API (`GET /v1/models/{id}`), and OpenRouter's from its own `/models` list, with its per-call cost: both are the providers' live sources. | Design, 2026-12-20: match live (feedback-match-live-dont-ask); LiteLLM lists 6 OpenRouter models against OpenRouter's 479 (E11). |
| D16b | With `AGENTD_BEDROCK_REGION` set and `AGENTD_MODEL_PRICES_URL` empty, agentd refuses to start, naming both variables: no Bedrock model could be accepted or get its limits. | Design, 2026-12-20 (plan audit round 1) |
| D17 | A Bedrock model the list does not have fails its step as a fatal model error naming the model, as an unlisted OpenRouter model does (`windows.rs:23`). Before any list has been read, the error is retryable. | Design, 2026-12-20 |
| D18 | A call's cost is its usage at the list's rates for the exact id, so a geo profile's 10% is counted. A missing cache rate counts as the input rate. | Design, 2026-12-20: Bedrock returns no cost (dependencies F7) |
| D19 | A budgeted session may name a `bedrock/` id only when the list prices it, as a budgeted session needs a priced Anthropic model today. `budgetable` (`shared/src/prices.rs:113`) treats a `bedrock/` id as list-priced, not as one whose provider reports its cost like `openrouter/` ids. | Design, 2026-12-20 |

## Request bodies

| # | Decision | Source |
|---|---|---|
| D20 | InvokeModel body: the Anthropic provider's (`anthropic::body`) built for the id's Anthropic part (`claude-opus-4-5-20251101-v1:0`, so the thinking rule still matches), without `model` and `metadata`, with `anthropic_version: "bedrock-2023-05-31"` and, when the call compacts or carries a compaction block, `anthropic_beta: ["compact-2026-09-04"]`. | Design, 2026-12-20 (dependencies A1 to A4). `metadata` is not in Bedrock's request schema. |
| D21 | Converse body: `system` as one text block; messages as `text`, `toolUse` and `toolResult` blocks (`status: "error"` for a failed tool); tools as `toolConfig.tools[].toolSpec` with `inputSchema.json`; `inferenceConfig.maxTokens` always set. No cache points and no effort: neither is common across vendors. A compaction is the handoff prompt, as for OpenAI-compatible models. | Design, 2026-12-20, as the OpenAI-compatible body maps the same blocks (`engine/src/model/openai.rs:31`; dependencies F8 to F10) |
| D22 | Converse reply: `text` and `toolUse` blocks become content; `reasoningContent` text becomes the reply's reasoning, as the OpenAI-compatible client reads `reasoning`; `stopReason` `end_turn`, `tool_use` and `max_tokens` map to their stop kinds and any other ends the turn; usage reads `inputTokens`, `outputTokens`, `cacheReadInputTokens` and `cacheWriteInputTokens`. | Design, 2026-12-20 (dependencies F11, F12) |

## Errors, budget, metrics

| # | Decision | Source |
|---|---|---|
| D23 | Bedrock statuses map through `ModelError::from_status` unchanged: 408, 409, 429 and 5xx retry with backoff (honouring `retry-after`); 400, 403, 404 and 424 fail at once. A credential lookup failure is retryable. Both APIs share one error set. | Design, 2026-12-20 (dependencies A15, A16, F13) |
| D24 | The provider's name is `bedrock` in the account-wide budget (`AGENTD_MODEL_RPM`, `AGENTD_MODEL_ITPM`) and the `provider` metric label, given by its route's `name()` (D29). Whether a thread compacts with the provider compaction or the handoff prompt is the route's `compaction(id)`: an Anthropic API id, and a Bedrock Anthropic id mapped to its Anthropic name (drop the profile prefix, `anthropic.` and the `-v<N>[:<M>]` suffix), use the provider compaction when that name's `anthropic` entry in LiteLLM's list has `supports_anthropic_compaction`, and the handoff prompt otherwise; every other model uses the handoff prompt. Before the list is read, Anthropic models use the provider compaction, as today. `engine/src/worker/compact.rs:114` asks the route instead of comparing providers. | Design, 2026-12-20 (dependencies A3b, A17, A18, E12); CodeRabbit review on PR 138; User, 2026-12-20: "remove any managed list" (no built-in list of models without compaction) |

## Code shape

| # | Decision | Source |
|---|---|---|
| D29 | The route is a strategy per provider. A `ModelRoute` trait in `shared` holds what differs by provider: `name()`, `claims(id)` (the id is this provider's), `accepts(id)` (the catalog check, D2 and D4a), `price(id, prompt_tokens)` and `budgetable(id)`, and `compaction(id)` (D24). Three routes, tried in this order, the first that claims the id wins: `BedrockRoute` (`bedrock/` prefix), `OpenRouterRoute` (`openrouter/` prefix), `AnthropicRoute` (no provider prefix: none of the others claimed it and the id has no `/`). An id no route claims is refused. `ModelCatalog`, `prices::budgetable`, the cost lookup, the engine's `ModelRouter` and `compact.rs` ask the routes; the `Provider` enum and its matches are removed. The engine pairs each enabled route with its `ModelClient`. A new provider is one new route and no edit to those call sites. | User, 2026-12-20: "It must use a good strategy pattern there to determine the rout[e]". Industry practice: LiteLLM resolves the provider from the id's prefix (`get_llm_provider`) and each provider implements a `BaseConfig` with its own `transform_request` and `transform_response`; the Vercel AI SDK's provider registry resolves `providerId:modelId` to a provider object (dependencies E13, E14). |
| D30 | Inside Bedrock, the API is a second strategy: a `BedrockApi` trait with `serves(id)`, `operation()` (`invoke` or `converse`), `body(req)` and `parse(reply)`. `InvokeApi` serves Anthropic models (D6) and `ConverseApi` every other model (D7), tried in that order. `BedrockModel` picks the first that serves the id and runs the signing, the POST and the status mapping once for both. | User, 2026-12-20: "It must use a good strategy pattern there to determine the rout[e]"; the Vercel AI SDK splits Bedrock the same way (dependencies E3). |

## Deployment

| # | Decision | Source |
|---|---|---|
| D25 | Only `loop` and `all` replicas call Bedrock, so only the service accounts of those roles get the Bedrock role: for each deployed one, the IRSA annotation through `roles.<role>.serviceAccount.annotations`, or a Pod Identity association on `<release>-<role>` (`<release>-loop`, `<release>-all`). D26 applies to each. No chart code changes. | Design, 2026-12-20 (AWS Well-Architected SEC03-BP02, grant least privilege access; `deploy/helm/agentd/templates/serviceaccounts.yaml:12`) |
| D26 | With `networkPolicy.enabled`, Pod Identity needs `extraEgress` to `169.254.170.23/32` and `fd00:ec2::23/128` on port 80; the docs show the rule. IRSA needs nothing more. | Design, 2026-12-20 (`deploy/helm/agentd/values.yaml:107` excludes `169.254.0.0/16`; `extraEgress` at `:109`; dependencies C3) |
| D27 | The IAM policy allows `bedrock:InvokeModel` (it covers Converse) on the inference profile ARNs and, under a `bedrock:InferenceProfileArn` condition, on the foundation-model ARNs they route to; an id with no profile prefix (`amazon.nova-pro-v1:0`) needs its own foundation-model ARN in the Bedrock region, with no condition. No streaming, list or Marketplace actions: an admin enables each model's first use. | Design, 2026-12-20: least privilege (dependencies A20, A21, F14) |
| D28 | This spec PR first, then one agentd code PR of ordered commits. | User, 2026-12-20 ("Spec pr comes first"); memory `feedback-agentd-fewer-prs` |

## Out of scope

- Bedrock API keys, bedrock-mantle, Chat Completions and Responses on Bedrock, and Claude Platform on AWS.
- Application inference profile ARNs as ids: the list has no entry for them.
- Direct routes to OpenAI's, Google's and other vendors' own APIs: their models go through OpenRouter (D1a).
- Streaming, and embedding, image, video and speech models.
