# ADR 0001: Amazon Bedrock as a model provider

Status: Accepted
Date: 2026-12-20
Deciders: the user (Elmanuel1)
Scope: agentd's model router, a new `model-bedrock` adapter crate on `aws-sdk-bedrockruntime`, the list-price parser
and `AGENTD_MODEL_PRICES_URL`'s default; the wire does not change

## Context

Operators running agentd on AWS want agents to call models through Amazon Bedrock: AWS billing, workload identity
instead of an API key, and Bedrock's other vendors' models. agentd picks a provider by the model id:
the Anthropic Messages API for ids without a `/`, and an OpenAI-compatible API (OpenRouter) for `vendor/model` ids
(`engine/src/model/router.rs:21`). Each provider reports a model's limits from its own models API and prices come
from a public list.

Bedrock differs in three ways that shape the design. It has no models API and returns no cost (dependencies F7).
Anthropic models need InvokeModel for compaction, which Converse does not support (F5). Other vendors' models are
served with tool calls through Converse, and only some through Chat Completions (F1, F3).

## Decision

1. An agent names a Bedrock model as `bedrock/<Bedrock id>`, as LiteLLM does; the id after the prefix is sent
   unchanged, so the operator picks the profile (`global.`, `us.`) in the id. The provider is on when
   `AGENTD_BEDROCK_REGION` is set.
2. Ids whose model is Anthropic's go to InvokeModel with agentd's existing Anthropic body; every other id goes to
   Converse with a new body mapping.
3. Requests go through AWS's `aws-sdk-bedrockruntime` crate, as agentd's other AWS clients do, with credentials from
   `aws_common::sdk_config` (the AWS default chain: static keys, IRSA, EKS Pod Identity, an optional assumed role). It
   sends through AWS's pooled HTTP client, which keeps TCP keepalive on.
4. Limits and per-token prices come from LiteLLM's public model list, read at start and once a day, keyed by the
   Bedrock id, the deployment region's entry first. The same list is the Anthropic API's price list, so agentd reads one list;
   Anthropic and OpenRouter limits are read from their own APIs.
5. Each provider has an explicit id prefix (`bedrock/`, `openrouter/`); a bare id is the Anthropic API's, as live
   names it. The route is a strategy per provider (`ModelRoute`: Bedrock, OpenRouter, Anthropic), and inside Bedrock
   the API is a second strategy (`InvokeApi`, `ConverseApi`). The catalog, prices, budget, router and compaction ask
   the route, so a new provider is one new route.
6. The client lives in a new adapter crate, `model-bedrock`, that implements the engine's model port, so the engine
   gains no AWS dependency.

## Alternatives considered

- **One deployment-wide switch** (`CLAUDE_CODE_USE_BEDROCK` style): agents keep Anthropic ids and every Anthropic
  model goes to Bedrock. Rejected by the user: Bedrock and the Anthropic API cannot run side by side, and other
  vendors' models are left out.
- **Converse for every model, Anthropic's included:** one body. Rejected: no compaction (F5), and agentd's thread
  compaction depends on it.
- **bedrock-mantle's OpenAI-compatible API, reusing the OpenRouter client:** rejected; no cross-region profiles
  (F2), Anthropic models only through Messages there, and AWS calls it a compatibility option.
- **Hand-signed `reqwest` requests with `aws-sigv4`:** no new crate, but agentd would own signing, endpoints and
  Converse's wire format, where its other AWS clients use the SDK. Rejected by the user.
- **Limits from operator config or a built-in table:** exact but manual or stale, and no prices, so budgets would
  refuse every Bedrock model. The user chose the LiteLLM list.
- **Bedrock API keys:** AWS ranks long-term bearer keys last; least privilege keeps role credentials only.

## Consequences

- Any Bedrock chat model with tool calls that LiteLLM's list has runs an agent, with limits, cost and session
  budgets. agentd keeps no model list: `AGENTD_MODELS`, the built-in Anthropic ids and the built-in
  Anthropic prices are removed. The catalog is LiteLLM's `anthropic` and Bedrock entries plus the OpenAI-compatible
  provider's `/models` list, so a new model needs no agentd release. Anthropic models keep signed thinking, and those Bedrock serves compaction for keep the provider
  compaction; the rest compact with the handoff prompt.
- Limits and prices depend on a community-maintained list: a new model can be missing until the list adds it (its
  step fails, naming the model), and a wrong rate under- or over-counts a budget. Operators can point
  `AGENTD_MODEL_PRICES_URL` at their own copy.
- Converse models other than Amazon Nova and Ergo get no prompt caching (D39), none gets an effort setting, and they and compact with the handoff prompt.
- Models Bedrock serves only on mantle are refused at agent create once the model list is read, since it does not hold their `bedrock_mantle/` keys; one created before that read fails its steps without calling Bedrock, retryably until the list is read and then fatally.
- Where Bedrock is on and credentials come from IRSA or Pod Identity, each `loop` or `all` service account needs a
  Bedrock role; Pod Identity with the network policy on needs one egress rule for those pods.
- An OpenRouter id is written with its prefix: an agent naming `anthropic/claude-opus-5.5` is refused and must name
  `openrouter/anthropic/claude-opus-5.5`.
