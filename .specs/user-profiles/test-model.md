# Test model: user profiles

This file says what can vary in a request to user profiles, and what must happen for each combination. A generator, a
tool kept outside this repo, reads it with [requirements.md](requirements.md) and writes
[test-scenarios.md](test-scenarios.md). Change this file, never the generated one.

## How to read it

- **Model:** one group of things that vary together, such as the fields of a create. Its risk sets how much is tested.
- **Parameter:** one thing that varies, with its values. A `~` marks a value that must be refused, and a scenario holds at
  most one of them.
- **Role:** `input` is a value that can decide the answer. `data` is a value that must not change it.
- **Constraint:** a combination that cannot exist.
- **Condition:** when a requirement applies. An `outcome` says what the answer must be. A `check` is one more thing to
  verify on an answer that an outcome decides.
- **Own case:** a single test that no combination expresses, such as two updates at once.

In `test-scenarios.md`, **Strength** is `all` when every combination is listed. `6-way` means that every six values that
can occur together do so in at least one scenario, and `4-way` the same for every four. **Proves** names the
requirements that decide the answer, and **Checks** the ones verified beside it.

## Models

| Model | Risk | Covers |
|---|---|---|
| fields | data-loss | the name, access type and body shape of a create or update |
| details | data-loss | the values inside `external_user_details` |
| metadata | data-loss | metadata on a create, and merged on an update |
| reach | security | which caller may read, change or delete which profile |
| list | none | sorting, the status filter, the page size and the cursor |
| start | security | which profile a new session may name |
| naming | security | the name a provider gets on each model call |

## Parameters

| Model | Parameter | Role | Values |
|---|---|---|---|
| fields | op | input | create, update |
| fields | name | input | absent, null, 1-char, 255-chars, ~empty, ~256-chars, ~null-char |
| fields | access | input | absent, null, application, passthrough, ~other |
| fields | body | input | known-fields, ~unknown-field, ~enforcement-status, ~enforcement-actions, ~programs, null-details, null-metadata |
| fields | stored | data | nothing-set, all-set |
| details | op | input | create, update |
| details | stored | input | nothing-set, all-set |
| details | text-field | data | email_hash, name_hash, reference_id |
| details | text | input | absent, 1-char, 255-chars, ~empty, ~256-chars, ~null-char, null |
| details | country | input | absent, upper-case, ~lower-case, ~three-letters, ~not-ascii, null |
| details | account | input | absent, active, blocked, ~other, null |
| details | entity | input | absent, business, ~other, null |
| details | onboarded | input | absent, past, 60s-ahead, ~61s-ahead, ~before-year-0, ~not-a-time, null |
| metadata | op | input | create, update |
| metadata | stored | input | 0-keys, 15-keys, 16-keys |
| metadata | new-keys | input | 0, 1, 16, ~17 |
| metadata | same-key | input | not-sent, replaced, deleted |
| metadata | key-size | input | 64-chars, ~65-chars, ~null-char |
| metadata | value-size | input | 512-chars, ~513-chars, ~null-char, ~null |
| reach | op | input | retrieve, update, delete |
| reach | profile | input | own, other-workspace, ~other-organization, ~deleted, ~never-made, ~wrong-prefix, ~19-chars, ~33-chars, ~other-character |
| reach | beta | input | none, sent |
| list | order-by | input | absent, created_at, name, ~other |
| list | order | input | absent, desc, asc, ~other |
| list | limit | input | absent, 1, 100, ~0, ~101 |
| list | status | input | absent, unrestricted, others-only, both, ~unknown |
| list | page | input | first, next, ~invalid |
| list | query | input | known, ~unknown-parameter |
| list | beta-parameter | data | absent, sent |
| list | status-spelling | data | brackets, plain |
| list | names | data | mixed-case, same-name, some-missing, non-ascii |
| start | header | input | absent, own, other-workspace, ~empty, ~malformed, ~twice, ~never-made, ~deleted, ~other-organization |
| start | body | input | no-profile, ~user_profile_id |
| start | origin | input | api, deployment |
| start | user-id-in-metadata | data | absent, present |
| naming | profile | input | kept, deleted-since, none |
| naming | provider | input | openai-compatible, messages-api, bedrock |
| naming | call | data | agent, helper-agent, compaction, grader |
| naming | user-id-in-metadata | data | absent, present |

## Constraints

| Model | Rule |
|---|---|
| fields | if op = create then stored = nothing-set |
| list | if status = absent then status-spelling = brackets |
| details | if op = create then stored = nothing-set |
| details | if text = absent then text-field = email_hash |
| metadata | if op = create then stored = 0-keys |
| metadata | if stored = 0-keys then same-key = not-sent |
| metadata | if new-keys = 0 then key-size = 64-chars |
| metadata | if new-keys = 0 and same-key != replaced then value-size = 512-chars |
| start | if origin = deployment then header = absent |
| start | if origin = deployment then body = no-profile |

## Conditions

| ID | Model | Kind | When | Expect |
|---|---|---|---|---|
| UP-3 | fields | outcome | name in (empty, 256-chars, null-char) | `400` `invalid_request_error` naming the field, nothing stored |
| UP-3 | fields | outcome | access = other | `400` `invalid_request_error` naming the field, nothing stored |
| UP-4 | fields | outcome | body in (unknown-field, enforcement-status, enforcement-actions, programs) | `400` `invalid_request_error`, nothing stored |
| UP-4 | fields | outcome | op = update and body = null-details | `400` `invalid_request_error` naming the field, nothing stored |
| UP-1 | fields | outcome | op = create and name in (absent, null, 1-char, 255-chars) and access in (absent, null, application, passthrough) and body in (known-fields, null-details, null-metadata) | a new profile with what was sent, `application` when no access type is sent |
| UP-6 | fields | outcome | op = update and name in (absent, null, 1-char, 255-chars) and access in (absent, null, application, passthrough) and body in (known-fields, null-metadata) | the profile with only the values sent replaced, `null` changing nothing |
| UP-2 | fields | check | op = create and name in (absent, null) and access != other and body in (known-fields, null-details, null-metadata) | |
| UP-2 | fields | check | op = update and name in (absent, null) and access != other and body in (known-fields, null-metadata) | |
| UP-3 | details | outcome | text in (empty, 256-chars, null-char) | `400` `invalid_request_error` naming the field, nothing stored |
| UP-3 | details | outcome | country in (lower-case, three-letters, not-ascii) | `400` `invalid_request_error` naming the field, nothing stored |
| UP-3 | details | outcome | account = other | `400` `invalid_request_error` naming the field, nothing stored |
| UP-3 | details | outcome | entity = other | `400` `invalid_request_error` naming the field, nothing stored |
| UP-3 | details | outcome | onboarded in (61s-ahead, before-year-0, not-a-time) | `400` `invalid_request_error` naming the field, nothing stored |
| UP-4 | details | outcome | op = update and text = null | `400` `invalid_request_error` naming the field, nothing stored |
| UP-4 | details | outcome | op = update and country = null | `400` `invalid_request_error` naming the field, nothing stored |
| UP-4 | details | outcome | op = update and account = null | `400` `invalid_request_error` naming the field, nothing stored |
| UP-4 | details | outcome | op = update and entity = null | `400` `invalid_request_error` naming the field, nothing stored |
| UP-4 | details | outcome | op = update and onboarded = null | `400` `invalid_request_error` naming the field, nothing stored |
| UP-1 | details | outcome | op = create and text in (absent, 1-char, 255-chars, null) and country in (absent, upper-case, null) and account in (absent, active, blocked, null) and entity in (absent, business, null) and onboarded in (absent, past, 60s-ahead, null) | the values sent, and `null` for the rest |
| UP-6 | details | outcome | op = update and text in (absent, 1-char, 255-chars) and country in (absent, upper-case) and account in (absent, active, blocked) and entity in (absent, business) and onboarded in (absent, past, 60s-ahead) | the values sent replaced, and the rest as stored |
| UP-6 | details | check | op = update and text in (absent, 1-char, 255-chars) and country in (absent, upper-case) and account in (absent, active, blocked) and entity in (absent, business) and onboarded in (absent, past, 60s-ahead) and stored = all-set | |
| UP-2 | details | check | text = absent and country in (absent, upper-case) and account in (absent, active, blocked) and entity in (absent, business) and onboarded in (absent, past, 60s-ahead) | |
| UP-2 | details | check | text in (absent, 1-char, 255-chars) and country = absent and account in (absent, active, blocked) and entity in (absent, business) and onboarded in (absent, past, 60s-ahead) | |
| UP-2 | details | check | text in (absent, 1-char, 255-chars) and country in (absent, upper-case) and account = absent and entity in (absent, business) and onboarded in (absent, past, 60s-ahead) | |
| UP-2 | details | check | text in (absent, 1-char, 255-chars) and country in (absent, upper-case) and account in (absent, active, blocked) and entity = absent and onboarded in (absent, past, 60s-ahead) | |
| UP-2 | details | check | text in (absent, 1-char, 255-chars) and country in (absent, upper-case) and account in (absent, active, blocked) and entity in (absent, business) and onboarded = absent | |
| UP-3 | details | check | text = 255-chars and country in (absent, upper-case) and account in (absent, active, blocked) and entity in (absent, business) and onboarded in (absent, past, 60s-ahead) | |
| UP-3 | details | check | text in (absent, 1-char, 255-chars) and country in (absent, upper-case) and account in (absent, active, blocked) and entity in (absent, business) and onboarded = 60s-ahead | |
| UP-3 | details | check | text in (absent, 1-char, 255-chars) and country in (absent, upper-case) and account = blocked and entity in (absent, business) and onboarded in (absent, past, 60s-ahead) | |
| UP-3 | metadata | outcome | new-keys = 17 | `400` `invalid_request_error` naming the field, nothing stored |
| UP-3 | metadata | outcome | key-size in (65-chars, null-char) | `400` `invalid_request_error` naming the field, nothing stored |
| UP-3 | metadata | outcome | value-size in (513-chars, null-char) | `400` `invalid_request_error` naming the field, nothing stored |
| UP-3 | metadata | outcome | stored != 0-keys and new-keys = 16 and value-size != null | `400` `invalid_request_error` naming the field, nothing stored |
| UP-3 | metadata | outcome | stored = 16-keys and new-keys = 1 and same-key != deleted and value-size != null | `400` `invalid_request_error` naming the field, nothing stored |
| UP-4 | metadata | outcome | value-size = null | `400` `invalid_request_error`, nothing stored |
| UP-1 | metadata | outcome | op = create and new-keys != 17 and key-size = 64-chars and value-size = 512-chars | the metadata sent, a stored key replaced or removed, the rest kept |
| UP-6 | metadata | outcome | op = update and stored = 0-keys and new-keys != 17 and key-size = 64-chars and value-size = 512-chars | the metadata sent, a stored key replaced or removed, the rest kept |
| UP-6 | metadata | outcome | stored = 15-keys and new-keys in (0, 1) and key-size = 64-chars and value-size = 512-chars | the metadata sent, a stored key replaced or removed, the rest kept |
| UP-6 | metadata | outcome | stored = 16-keys and new-keys = 0 and key-size = 64-chars and value-size = 512-chars | the metadata sent, a stored key replaced or removed, the rest kept |
| UP-6 | metadata | outcome | stored = 16-keys and new-keys = 1 and same-key = deleted and key-size = 64-chars and value-size = 512-chars | the metadata sent, a stored key replaced or removed, the rest kept |
| UP-6 | metadata | check | same-key = replaced and new-keys = 0 and key-size = 64-chars and value-size = 512-chars |  |
| UP-5 | reach | outcome | op = retrieve and profile in (own, other-workspace) | `200` with the profile |
| UP-6 | reach | outcome | op = update and profile in (own, other-workspace) | `200` with the changed profile |
| UP-8 | reach | outcome | op = delete and profile in (own, other-workspace) | `200` `user_profile_deleted`, and a retrieve is a `404` |
| UP-9 | reach | outcome | profile in (other-organization, deleted, never-made) | `404` `not_found_error`, nothing changed |
| UP-26 | reach | outcome | profile in (wrong-prefix, 19-chars, 33-chars, other-character) | `400` `invalid_request_error`, nothing changed |
| UP-24 | reach | check | beta = sent |  |
| UP-23 | list | outcome | order-by = other | `400` `invalid_request_error` |
| UP-23 | list | outcome | order = other | `400` `invalid_request_error` |
| UP-23 | list | outcome | limit in (0, 101) | `400` `invalid_request_error` |
| UP-23 | list | outcome | status = unknown | `400` `invalid_request_error` |
| UP-23 | list | outcome | page = invalid | `400` `invalid_request_error` |
| UP-23 | list | outcome | query = unknown-parameter | `400` `invalid_request_error` |
| UP-12 | list | outcome | status = others-only and order-by != other and order != other and limit in (absent, 1, 100) and page != invalid and query = known | an empty page with `next_page` `null` |
| UP-10 | list | outcome | status in (absent, unrestricted, both) and order-by != other and order != other and limit in (absent, 1, 100) and page != invalid and query = known | the organization's profiles of that page, in order |
| UP-10 | list | check | limit = absent and status != unknown and order-by != other and order != other and page != invalid and query = known |  |
| UP-10 | list | check | limit = 1 and status != unknown and order-by != other and order != other and page != invalid and query = known |  |
| UP-10 | list | check | page = next and status != unknown and order-by != other and order != other and limit in (absent, 1, 100) and query = known | |
| UP-12 | list | check | status in (unrestricted, both) and order-by != other and order != other and limit in (absent, 1, 100) and page != invalid and query = known |  |
| UP-11 | list | check | order-by = name and order in (absent, desc) and limit in (absent, 1, 100) and page != invalid and query = known and status != unknown |  |
| UP-11 | list | check | order-by = name and order = asc and limit in (absent, 1, 100) and page != invalid and query = known and status != unknown |  |
| UP-11 | list | check | order-by in (absent, created_at) and order in (absent, desc) and limit in (absent, 1, 100) and page != invalid and query = known and status != unknown |  |
| UP-11 | list | check | order-by in (absent, created_at) and order = asc and limit in (absent, 1, 100) and page != invalid and query = known and status != unknown |  |
| UP-14 | start | outcome | header in (empty, malformed, twice, never-made, deleted, other-organization) | `400` `invalid_request_error`, no session |
| UP-16 | start | outcome | body = user_profile_id | `400` `invalid_request_error`, no session |
| UP-13 | start | outcome | header in (own, other-workspace) and body = no-profile | a session that returns that `user_profile_id` |
| UP-15 | start | outcome | header = absent and body = no-profile | a session without `user_profile_id` |
| UP-15 | start | check | origin = deployment |  |
| UP-20 | naming | outcome | provider = bedrock | no name is sent |
| UP-18 | naming | outcome | provider = openai-compatible and profile != none | the profile ID, as `user` |
| UP-18 | naming | outcome | provider = messages-api and profile != none | the profile ID, as `metadata.user_id` |
| UP-19 | naming | outcome | provider = openai-compatible and profile = none | the session's own ID, as `user` |
| UP-19 | naming | outcome | provider = messages-api and profile = none | the session's own ID, as `metadata.user_id` |
| UP-20 | naming | check | provider != bedrock |  |
| UP-17 | naming | check | profile = deleted-since |  |

## Own cases

| ID | Case |
|---|---|
| UP-1 | two creates with one `reference_id` make two profiles |
| UP-2 | a profile made with an empty body has exactly the eleven fields, with `null`, `[]` and `{}` where nothing is set |
| UP-2 | an `onboarded_at` sent with the offset `-04:00` comes back as the same time in UTC, with six fraction digits |
| UP-3 | every value of `access_type`, `account_status` and `entity_type` is accepted, and a refusal names its field |
| UP-3 | a create with an empty metadata value is a `400` `invalid_request_error` naming `metadata` |
| UP-3 | an update that removes 17 metadata keys is a `400` `invalid_request_error` naming `metadata` |
| UP-3 | an update that removes a metadata key of 65 characters, or one with a null character, is a `400` `invalid_request_error` naming `metadata` |
| UP-3 | a metadata key that is an empty string is accepted on a create |
| UP-6 | an empty metadata value for a key that is not stored changes nothing |
| UP-6 | an update with an earlier time than the stored `updated_at` keeps the stored one |
| UP-7 | two overlapping updates of different fields both survive |
| UP-7 | of two overlapping updates of one field, the one applied last wins |
| UP-7 | with 15 keys stored, two overlapping updates that each add a different key store 16: the second is a `400` |
| UP-9 | an update that waits on a delete of the same profile is a `404`, and the profile stays deleted |
| UP-9 | an update of a profile that is not there is a `404` with `null` for `metadata`, and a `400` with an empty `name`, an unknown field, a `null` `country` or `null` for `external_user_details` |
| UP-10 | 21 profiles and no `limit` give 20 and a cursor; following it gives every profile once and then `null` |
| UP-10 | exactly `limit` profiles give `next_page` `null` |
| UP-10 | an organization with no profile gives an empty `data` and `next_page` `null` |
| UP-10 | a profile already read is deleted between two pages, and the next page skips one |
| UP-10 | a cursor sent with another `order` or `order_by` gives the page at that position in the new order |
| UP-10 | a list from any workspace returns the organization's profiles, and none of another organization's |
| UP-11 | `É` and `é` are not treated as the same letter |
| UP-13 | the ID is on the create response, the retrieve, the list and an update's response |
| UP-15 | a deployment run by hand with a valid profile header makes a session without `user_profile_id` |
| UP-16 | a session update that sends `user_profile_id` in its body is a `400` and changes nothing |
| UP-17 | a session keeps its ID after the profile is deleted, and through an update that carries another profile's header |
| UP-21 | a model call for a person with a name, details and metadata holds none of them |
| UP-22 | the profiles table has no history trigger, and the change feed's table list leaves it out |
| UP-22 | no log line of a create, update or refusal holds a profile's name, details or metadata |
| UP-24 | each of the three beta names leaves the shape of a create, retrieve, update, list and delete unchanged; an unknown one is a `400` |
| UP-25 | an organization with only a profile left is not deleted, and the refusal names `user_profiles` |
| UP-27 | a work token (`401`) and an environment key (`403` as a Bearer token, `401` in `x-api-key`) are each refused on all five endpoints |
