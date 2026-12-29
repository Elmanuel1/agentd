# User profiles: dependencies

Each fact the design rests on, with its evidence. `VERIFIED` rows were read in the code or in the vendor's
documentation on the date given; `ASSUMED` rows name what reopens them.

## Anthropic's User Profiles API

| # | Fact | Status | Evidence |
|---|---|---|---|
| A1 | A profile belongs to the whole organization, and its ID works on requests through any workspace in it. | VERIFIED | [Create user profiles and attribute requests](https://platform.claude.com/docs/en/manage-claude/user-profiles/attribute-requests), 2026-12-29 |
| A2 | The current API takes no beta header. The betas `user-profiles-2026-03-24`, `-08-18` and `-09-04` serve older shapes that leave out some fields. | VERIFIED | [Manage user profiles](https://platform.claude.com/docs/en/manage-claude/user-profiles/manage-profiles), [List](https://platform.claude.com/docs/en/api/user_profiles/list), 2026-12-29 |
| A3 | Every create makes a new profile, even for a `reference_id` already in use. The application stores the ID it gets back. | VERIFIED | Create user profiles and attribute requests, 2026-12-29 |
| A4 | A delete removes the profile and the details supplied for it, and cannot be undone. The profile endpoints then return `404` for the ID. | VERIFIED | Manage user profiles, 2026-12-29 |
| A5 | An update changes only the fields sent. `metadata` merges by key, and an empty string deletes a key. `null` in `external_user_details` is a `400`. So is `enforcement_status` or `enforcement_actions` in a create or an update. | VERIFIED | Manage user profiles, 2026-12-29 |
| A6 | `account_status` records the application's own decision and is separate from `enforcement_status`. | VERIFIED | Manage user profiles, 2026-12-29 |
| A7 | A model request carries the ID in `anthropic-user-profile-id`. A malformed or unrecognized ID is a `400` `invalid_request_error`. The application takes the ID from its own record, never from its client. | VERIFIED | Create user profiles and attribute requests, 2026-12-29 |
| A8 | Managed Agents sessions ignore the header. | VERIFIED | Create user profiles and attribute requests, "If you use Claude Managed Agents", 2026-12-29 |
| A9 | A conversation keeps one profile ID; for a `passthrough` profile a switch can drop earlier thinking blocks. | VERIFIED | Create user profiles and attribute requests, 2026-12-29 |
| A10 | A list sorts by `created_at` or by `name`, `desc` by default. By name, the case of ASCII letters is ignored and a profile with no name comes last in either direction. `next_page` is `null` on the last page. | VERIFIED | List, 2026-12-29 |
| A11 | Anthropic reports a restriction or a ban in `enforcement_status` and `enforcement_actions` of a profile created with it. | VERIFIED | Manage user profiles, "Check whether Anthropic has restricted or banned a user profile", 2026-12-29 |
| A12 | Amazon Bedrock takes a profile ID in the body field `user_profile_id`. The profile is created in an Anthropic organization, and the AWS account is linked to that organization first. | VERIFIED | [Use user profiles on a cloud platform](https://platform.claude.com/docs/en/manage-claude/user-profiles/platforms), 2026-12-29 |
| A13 | A create takes at most 16 `metadata` keys, and its values must be non-empty strings. Its `name` may be `null`; its `access_type` may not. | VERIFIED | [Create](https://platform.claude.com/docs/en/api/user_profiles/create), 2026-12-29 |

## Model providers

| # | Fact | Status | Evidence |
|---|---|---|---|
| B1 | OpenRouter asks for a stable name per end user in `user`, so that an abuse block can apply to that user. | VERIFIED | [User tracking](https://openrouter.ai/docs/guides/administration/user-tracking), 2026-12-28 |
| B2 | The Messages API takes an opaque ID of at most 512 characters in `metadata.user_id`, with no personal data. | VERIFIED | [Create a message](https://platform.claude.com/docs/en/api/messages/create), 2026-12-28 |
| B3 | The Bedrock adapter removes `metadata` from the body it sends. | VERIFIED | `crates/adapters/model-bedrock/src/invoke.rs` |

## agentd today

| # | Fact | Status | Evidence |
|---|---|---|---|
| E1 | Every model call, those of helper agents, compaction and graders included, is built from one request that carries one name for the provider. | VERIFIED | `crates/engine/src/worker/request.rs` |
| E2 | A session is stored as one JSON document, and `deployment_id` is left out of it when there is none. | VERIFIED | `crates/resources/sessions/src/types.rs` |
| E3 | Environments are the model for a resource that belongs to an organization. | VERIFIED | `crates/resources/environments`, `crates/adapters/store-postgres/src/entities/environments.rs` |
| E4 | A deployment makes its sessions itself. A scheduled fire has no caller, and a run by hand does not read the header. | VERIFIED | `crates/api/src/deps.rs`, `crates/resources/deployments/src/routes.rs` |
| E5 | Migrations end at V38 on `main`. | VERIFIED | `crates/adapters/store-postgres/migrations` |
| E6 | The scripted test model picks its replies by the name a request gives its end user, which is the agent's name today. #146 makes it pick them by the system prompt. | VERIFIED | `conformance/mock_model.py` |
| E7 | An organization delete is one `DELETE` of its row, and Postgres refuses it while a row of another table names the organization. | VERIFIED | `crates/adapters/store-postgres/src/entities/organizations/delete.rs` |

## Assumed

| # | Fact | Status | Reopened by |
|---|---|---|---|
| C1 | Live takes `null` for `name` or `access_type` in an update as "not sent". Its reference types both as nullable and does not say what `null` does. | ASSUMED | Live's documentation or a probe showing that `null` clears the name or is refused |
| C2 | Live refuses `null` inside `external_user_details` on a create, as it does on an update. Its guide states the refusal for an update only, and its reference types the fields as nullable. | ASSUMED | Live's documentation or a probe showing that a create takes `null` |
| C3 | Live counts the 16 `metadata` keys on the profile an update leaves, not on the keys the update sends. | ASSUMED | Live's documentation or a probe |
| C4 | Live refuses `null` for the whole of `external_user_details`, for `metadata` and for a `metadata` value, on a create and on an update. Its [Create](https://platform.claude.com/docs/en/api/user_profiles/create) reference, read 2026-12-29, types them as optional and not nullable, and does not state the refusal. | ASSUMED | Live's documentation or a probe showing that one of them takes `null` |
| C5 | Live answers a malformed profile ID in the path with a `400`, as a live probe showed for a malformed agent ID (`crates/shared/src/error.rs`). Its documentation does not say. | ASSUMED | Live's documentation or a probe showing a `404` |
