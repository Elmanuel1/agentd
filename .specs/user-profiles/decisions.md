# User profiles: decisions

A user profile is a record an application keeps in agentd for one of its end users. The application names the
profile when it creates a session, and agentd names it to the model provider on every call of that session. Amazon
Bedrock is the exception: it is sent no name (D12). A provider that blocks abuse then blocks one end user, not
everyone the application serves. The API is Anthropic's
User Profiles API ([dependencies](dependencies.md) A1 to A9), and the reasons are in
[ADR 0001](adr/0001-user-profiles-name-the-end-user.md).

This is the plan runtime-parity D37 left to its own initiative.

## The API

| # | Decision | Source |
|---|---|---|
| D1 | agentd serves live's five endpoints under `/v1/user_profiles`: create, list, retrieve, update and delete. Fields, limits and defaults are live's. | User, 2026-12-29 ("find the equivalent in anthropic live", then "yes, replace it with user profiles, one per person") |
| D2 | A profile belongs to the organization, so its ID works in every workspace of that organization. | Matches live (A1) |
| D3 | agentd serves one response shape, live's current one, with or without one of the three `user-profiles-` beta names agentd knows (A2). The older betas' `external_id`, `external_user_onboarded_at` and `trust_grants` are not served. | Live's current API needs no beta (A2) |
| D4 | `enforcement_status` is always `unrestricted`, `enforcement_actions` always empty, and both `programs` always `null`. agentd makes its profile IDs itself and registers none with Anthropic. Anthropic reports restrictions and bans only on profiles created there (A11), so agentd has nothing to fill these fields from. | User, 2026-12-29 (plan approved) |
| D5 | `external_user_details.account_status` is the application's own note. agentd stores it and refuses nothing because of it. | Matches live (A6) |
| D6 | On a create, `null` for a field is the same as leaving it out, and so it is for `name`, `access_type` and `metadata` on an update. On an update, `null` for `external_user_details` or a field inside it is a `400`: a stored detail cannot be cleared. `null` for a `metadata` value is a `400` on both. | Matches live (A14, A15) |
| D20 | An update's body is checked before its profile is looked up, so a bad value is a `400` also for a profile that does not exist. Only the count of keys after the merge needs the profile. | Matches live (A17) |
| D21 | `page` is the cursor most agentd lists share (`crates/shared/src/page.rs`), a position in the sorted list. Sent with another sort order, it is read as a position in that order, where live refuses it (A19). | The shared cursor, not one for this list alone |
| D22 | A profile leaves out live's `policy_attestations`, and always gives a time six fraction digits, where live gives a time with no fraction none (A20). | Live's reference does not list the field, so what it holds is unknown. Six digits is the format of every agentd time, and both forms are RFC 3339 |

## Naming the end user

| # | Decision | Source |
|---|---|---|
| D7 | A session create reads the profile from the `anthropic-user-profile-id` header, live's header for a model request. Live's own sessions ignore that header (A8), so reading it here goes one step past live. | User, 2026-12-29 (plan approved, this step included) |
| D8 | A malformed, unknown or deleted ID, or one of another organization, is a `400` `invalid_request_error`, and no session is created. | Matches live's model requests (A7) |
| D9 | The profile ID is kept in the session's document as `user_profile_id`, as `deployment_id` is. A session with no profile has no such field, so its response stays the same as live's. No column is added. | User, 2026-12-29 (plan approved) |
| D10 | The profile is fixed when the session is created. No update changes it. | A9: a conversation keeps one ID |
| D11 | Every model call of a session names its profile ID to the provider, Amazon Bedrock excepted (D12). A session with no profile names its own session ID. Both are opaque and hold nothing about the person, so they are sent as they are. | User, 2026-12-29 (plan approved) |
| D12 | The name goes in the field each provider has for it: `user` for OpenAI-compatible providers, `metadata.user_id` for the Messages API. Amazon Bedrock is sent none: its field for an end user takes the ID of a profile registered with Anthropic (A12), and agentd's are not. | B1, B2, B3, A12 |
| D13 | The session's `metadata` decides nothing. A `user_id` key in it is the application's own. | User, 2026-12-29 ("thats not the right solution") |
| D14 | Deleting a profile does not touch its sessions. They keep the ID and go on naming it; only new sessions are refused. | Keeps a running conversation working; a deleted ID identifies nobody |

## Storage

| # | Decision | Source |
|---|---|---|
| D15 | One table, `user_profiles` (V39), keyed by organization and profile. `org_id` references `organizations` with no cascade, so a profile, like a key or a workspace, keeps its organization from being deleted. | User, 2026-12-29 (plan approved); the key follows [controller-feed](../controller-feed/decisions.md) D3 and D4 |
| D16 | `user_profiles` stays out of the change feed and of resource history: a copy there would keep a person's details after a delete. | A4: a delete removes the details the application supplied |
| D17 | A profile is kept until the application deletes it. Copies in database backups last as long as the operator keeps its backups. | Only the application knows when a person has left |
| D18 | The migration ships with the code that needs it, in one feature PR after this one. | `scripts/ai-checks/rules.toml` |
| D19 | That feature PR is #146, reworked. Its rule, a hash of the session's `metadata.user_id`, is replaced by D11 and D13. Its change to the scripted test model stays (E6). | D13 |

Out of scope: [requirements.md](requirements.md#out-of-scope).
