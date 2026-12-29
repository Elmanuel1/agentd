# ADR 0001: A user profile names the end user to the model provider

Status: Accepted
Date: 2026-12-29
Deciders: the user (Elmanuel1)
Scope: the User Profiles API, the profile of a session, and the end-user name on model calls

## Context

A provider such as OpenRouter blocks abuse by the end-user name each call carries. agentd sends the agent's name
there, so one person's block stops every session of that agent. agentd needs to know which person a session is for,
and it must refuse a wrong ID instead of ignoring it.

## Decision

1. agentd serves Anthropic's User Profiles API. An application creates one profile per end user and stores its ID.
2. The application sends the ID in `anthropic-user-profile-id` when it creates a session. agentd refuses an ID it
   does not know and keeps a valid one on the session.
3. Each model call of the session names the profile ID to the provider. With no profile it names the session's ID, so
   a block then stops that session only.
4. Amazon Bedrock is sent no name. It has a field for one, `user_profile_id`, but the field takes only the ID of a
   profile created in an Anthropic organization that the AWS account is linked to. agentd makes its own IDs.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Read a `user_id` key from the session's metadata | Metadata is the application's own and is never checked, so a missing or misspelled key goes unnoticed. Live has no such rule. |
| Name only the session | A blocked person gets a new name with each new session, so the provider keeps meeting the same abuse under the account's key. |
| One name per company | One person's block stops their whole company. |
| Register each profile with Anthropic too, which would let Bedrock name the person | It needs an Anthropic organization and key, which an agentd that calls only other providers does not have. It also sends the person's details outside agentd. |
| Take the profile ID in the session's body | Live's session create has no such field, so its SDKs would not offer one. The header is where live's model requests carry the ID. |

## Consequences

- An application makes one more call per person, once, and stores one ID.
- Live's Managed Agents sessions ignore the header. An application that moves to live keeps working, but its sessions
  there are not tied to a profile.
- A session created without the header is accepted and has no `user_profile_id`. The application sees the omission
  there, not as an error.
- A block is seen only as the refused model call. `enforcement_status` does not show it.
- A profile, like a key or a workspace, keeps its organization from being deleted.
