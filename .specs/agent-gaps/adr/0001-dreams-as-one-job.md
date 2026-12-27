# ADR 0001: A dream is one job, run as a session

Status: Proposed
Date: 2026-12-27
Deciders: the user (Elmanuel1)
Scope: the `dreams` crate, its tables and the `/v1/dreams` routes

## Context

A dream reads past sessions and tidies a memory store. Live serves it as one job: create it, watch its status, use the
output store. agentd holds a `dreams` crate built on another idea, a cron schedule with run records and a model that
judges each note, and serves none of it. Live's Dreams is a research preview this account cannot call (dependencies
D8), so its documentation is the only source.

## Decision

1. A dream has live's routes, fields and statuses, and runs once.
2. It runs as an ordinary agentd session, with the output store attached and the past sessions mounted as text files.
   The loop, budget, compaction, usage and sandbox are the ones every session has.
3. The `dreams` row is the queue. A runner on any replica claims a due row, does one pass and sets when it is next due.
   Ids for the output store, the session and its first message are fixed at create, so a pass that is repeated finds what it already made. The
   session gets its first message only once the row says `running`, and an archived session's steps call no model, so a
   canceled dream's session does no work once clean-up is done.
4. Transcripts are untrusted: the agent gets file tools only and no network.

## Alternatives considered

- **Wait for access to live's Dreams:** no guessing at the prompt or error texts. The user chose to build now.
- **Keep the scheduled design and add live's routes over it:** two models of a dream in one crate, and live has no
  schedule, runs or gate to map them to.
- **Queue dreams on the cron fire queue:** no new columns, but that queue drops a fire with no repeating schedule.
- **Finish dreams from the change feed:** quicker than a 30 s check, but a dream would then not run without the feed.
- **One analyst per transcript, as the recipe does:** faster on many transcripts. One agent needs no coordination of
  edits to the same notes, and compaction covers length.

## Consequences

- `dream_runs` is dropped and `dreams` changes shape. Neither was ever served.
- A nightly dream is the caller's own scheduled request, as on live.
- A dream needs a running `cloud` worker.
- When access is granted, the prompt and error texts are checked against live.
