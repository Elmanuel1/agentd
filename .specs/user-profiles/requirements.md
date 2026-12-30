# Requirements: user profiles

**Date:** 2026-12-29
**Format:** EARS (Easy Approach to Requirements Syntax). Each requirement uses one pattern:

| Pattern | Template |
|---|---|
| Ubiquitous | The `<system>` shall `<response>`. |
| Event-driven | When `<trigger>`, the `<system>` shall `<response>`. |
| State-driven | While `<state>`, the `<system>` shall `<response>`. |
| Unwanted behaviour | If `<condition>`, then the `<system>` shall `<response>`. |

**Systems:** *agentd* (the HTTP API) and *the loop* (the worker that runs a session and calls the model).

**Terms:**
- **User profile:** an application's record of one of its end users, with an ID `uprof_…`.
- **Provider:** the service a model call goes to, such as OpenRouter or the Messages API.

**Build order:** this spec, then one feature PR (#146, reworked): V39 and the five endpoints (UP-1 to UP-12 and UP-23
to UP-27), the session header (UP-13 to UP-17), the name sent to the provider (UP-18 to UP-20). The same PR makes the
scripted test model, `conformance/mock_model.py`, pick its replies by the system prompt. It picks them by the end-user
name today, which UP-18 and UP-19 change (E6). The agents of `conformance/python/test_runtime.py` that have a script of
their own get a system prompt that names it. A test suite outside this repo that names its scripts by agent, such as
`agentd-worker`'s, changes to the system prompt before it takes the new agentd.

Source decisions: [decisions.md](decisions.md). Evidence: [dependencies.md](dependencies.md). The decision record:
[ADR 0001](adr/0001-user-profiles-name-the-end-user.md).

## The profile

| ID | Requirement |
|---|---|
| UP-1 | When `POST /v1/user_profiles` is called, agentd shall create a new profile and return it, with every field optional and `access_type` `application` when none is sent. `null` for `access_type`, `name`, `metadata`, `external_user_details` or a field inside `external_user_details` is the same as not sending it. |
| UP-2 | agentd shall return a profile with exactly these fields: `type` (`user_profile`), `id`, `access_type`, `created_at`, `updated_at`, `enforcement_actions` (`[]`), `enforcement_status` (`unrestricted`), `external_user_details`, `metadata`, `name`, and `programs` (`cyber` and `efs`, both `null`). A detail or name never set is `null`. Times are in UTC with six fraction digits. |
| UP-3 | If a create or update sends a value outside these limits, then agentd shall return `400` `invalid_request_error` naming the field and store nothing: `access_type` is `application` or `passthrough`; `name`, `email_hash`, `name_hash` and `reference_id` have 1 to 255 characters; `country` is two upper-case ASCII letters; `account_status` is `active`, `suspended` or `blocked`; `entity_type` is `individual`, `business`, `non_profit` or `government`; `onboarded_at` is an RFC 3339 time at most 1 minute in the future, and not before the year 0 in UTC; `metadata` has at most 16 keys in the request, keys to remove included, and at most 16 once an update is merged in, each of up to 64 characters, with values up to 512, and a create sends no empty value. No text holds a null character, which Postgres cannot store. |
| UP-4 | If a create or update sends `null` for a `metadata` value, or a field agentd does not know or sets itself (`enforcement_status`, `enforcement_actions`, `programs`), then agentd shall return `400` `invalid_request_error` and store nothing. If an update sends `null` for `external_user_details` or for a field inside it, then agentd shall return `400` `invalid_request_error` naming the field and store nothing. |
| UP-5 | When `GET /v1/user_profiles/{id}` names a profile of the caller's organization, agentd shall return it, from any workspace of that organization. |
| UP-6 | When `POST /v1/user_profiles/{id}` is called, agentd shall replace only the fields sent, merge `metadata` by key, delete a key sent as an empty string, and set `updated_at` to the time of the update, or keep the stored time when that is later; `null` for `name`, `access_type` or `metadata` changes nothing. |
| UP-7 | When two updates of one profile overlap, agentd shall keep every field that either changed, and for a field both changed, the value of the update applied last. |
| UP-8 | When `DELETE /v1/user_profiles/{id}` names a profile of the caller's organization, agentd shall delete it and return `200` with `id`, `user_profile_id` and `type` `user_profile_deleted`. |
| UP-9 | If a retrieve, update or delete names a profile that does not exist, was deleted, or belongs to another organization, then agentd shall return `404` `not_found_error`. An update of such a profile whose body UP-3 or UP-4 refuses is a `400` first. |
| UP-24 | When a request to a profile endpoint carries the beta header `user-profiles-2026-03-24`, `user-profiles-2026-08-18` or `user-profiles-2026-09-04`, agentd shall answer in the same shape as without it. An unknown beta name is a `400`, as on every endpoint. |
| UP-26 | If the ID in the path of a retrieve, update or delete is not `uprof_` followed by 20 to 32 ASCII letters or digits, then agentd shall return `400` `invalid_request_error`. |
| UP-27 | If a session's work token calls a profile endpoint, then agentd shall return `401` `authentication_error`; if an environment key does, `403` `permission_error` when it is sent as a Bearer token, and `401` `authentication_error` when it is sent in `x-api-key`. None of these returns or changes a profile. |

## The list

| ID | Requirement |
|---|---|
| UP-10 | When `GET /v1/user_profiles` is called, agentd shall return the organization's profiles in `data`, `limit` of them (1 to 100, 20 by default), and in `next_page` the cursor of the next page, or `null` on the last. A page starts at a position in the sorted list, so a profile created or deleted between two pages can repeat one or skip one. A cursor sent with another `order` or `order_by` is read as a position in that order. |
| UP-11 | agentd shall sort the list by `order_by` (`created_at` by default, or `name`) in the direction of `order` (`desc` by default, or `asc`), ignore the case of ASCII letters in a name, put profiles with no name last in either direction, and break ties by ID. |
| UP-12 | Where `enforcement_status[]` (or `enforcement_status`) is sent, agentd shall return every profile when `unrestricted` is among its values and none when only `pending`, `restricted` or `banned` are. |
| UP-23 | If a list sends a `limit` outside 1 to 100, another value of `order`, `order_by` or `enforcement_status[]`, a `page` that is no cursor, or an unknown parameter other than `beta`, then agentd shall return `400` `invalid_request_error`. |

## Starting a session for a person

| ID | Requirement |
|---|---|
| UP-13 | When `POST /v1/sessions` carries `anthropic-user-profile-id` naming a profile of the caller's organization, agentd shall keep that ID on the session and return it as `user_profile_id` wherever it returns the session. |
| UP-14 | If the header is empty, malformed, sent more than once, or names a profile that does not exist, was deleted, or belongs to another organization, then agentd shall return `400` `invalid_request_error` and create no session. The profile is checked once, while the create is handled; a later delete leaves the session as UP-17 says. |
| UP-15 | When a session is created without the header, or by a deployment, scheduled or run by hand, agentd shall leave `user_profile_id` out of the session, whatever header the run request carries. |
| UP-16 | If a session create or update sends `user_profile_id` in its body, then agentd shall refuse it as it refuses any unknown field. |
| UP-17 | While a session exists, agentd shall keep its `user_profile_id`, also after the profile is deleted, and whatever header a session update carries. |

## Naming the person to the provider

| ID | Requirement |
|---|---|
| UP-18 | While a session has a `user_profile_id`, the loop shall send that ID as the end user's name on every model call of the session to a provider that takes a name (UP-20), those of helper agents, compaction and graders included. |
| UP-19 | While a session has no `user_profile_id`, the loop shall send the session's own ID as that name to a provider that takes a name (UP-20), whatever the session's `metadata` holds. |
| UP-20 | The loop shall send the name as `user` to an OpenAI-compatible provider and as `metadata.user_id` to the Messages API, and shall send none to Amazon Bedrock. |

## Privacy

| ID | Requirement |
|---|---|
| UP-21 | agentd shall send a provider no field of a profile other than its ID. |
| UP-22 | The change feed and resource history shall not capture `user_profiles`, and agentd shall write no `name`, `external_user_details` or `metadata` of a profile to a log. |
| UP-25 | If `agentd organization delete` names an organization that has a user profile, then agentd shall delete nothing and name a table that still names the organization; when only profiles name it, that table is `user_profiles`. |

## Statements per operation

| Operation | Statements |
|---|---|
| create | 1 `INSERT` |
| retrieve | 1 `SELECT` by primary key |
| list | 1 `SELECT` of `limit` + 1 rows; 0 when the filter leaves out `unrestricted` |
| update | 2 in one transaction: a `SELECT … FOR UPDATE` by primary key, then an `UPDATE` by primary key |
| delete | 1 `DELETE … RETURNING` by primary key; 0 rows is a `404` |
| session create with the header | 1 more than today: a `SELECT` by primary key |
| model call | none more than today: the ID is in the session's document |

The table is `user_profiles (org_id, user_profile_id, name, created_at, doc)`, with the primary key `(org_id,
user_profile_id)`, an index on `(org_id, created_at desc, user_profile_id desc)`, and a foreign key from `org_id` to
`organizations` with no cascade. A sort by name has no index of
its own: it reads one organization's profiles, and it is a listing a person asks for, not a step of a session.

## Rollout

An older agentd ignores the header, and it drops `user_profile_id` from a session it saves. While old and new replicas run together, a session can therefore lose its profile and name itself from then
on (UP-19). To avoid that, an application starts sending the header once every replica is upgraded. A session created
before the upgrade has no profile and names itself to the provider from then on (UP-19). A provider's usage report
groups by that name, so its groups change once.

## Docs to update

The feature PR updates `docs/configuration.md` (what blocks an organization delete, and who a model call is for) and
the docstring of `conformance/mock_model.py`.

## Out of scope

- Finding out that a provider blocked an end user, and showing it in `enforcement_status` (D4).
- Registering each profile with Anthropic (ADR 0001, alternatives).
- Enrollment URLs, trust grants and the older betas' field names (D3).
- Attaching a profile to a workspace.
- Naming a person on a session a deployment fires (E4).
- Sending a name to Amazon Bedrock (D12).
