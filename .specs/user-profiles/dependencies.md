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
| E4 | A session that a deployment fires has no caller behind it, so nobody sends it a header. | VERIFIED | `crates/api/src/deps.rs` |
| E5 | Migrations end at V38 on `main`. | VERIFIED | `crates/adapters/store-postgres/migrations` |

## Assumed

| # | Fact | Status | Reopened by |
|---|---|---|---|
| C1 | Live takes `null` for `name` or `access_type` in an update as "not sent". Its reference types both as nullable and does not say what `null` does. | ASSUMED | Live's documentation or a probe showing that `null` clears the name or is refused |
