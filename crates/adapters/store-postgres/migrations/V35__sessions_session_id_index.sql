-- The egress proxy controller reads a session's pair by its session id alone (V36). The primary key
-- leads with workspace_id, so it does not serve that read.
-- CONCURRENTLY, as V10: after a failed build, drop the INVALID index, run `flyway repair`, then
-- migrate again.
create index concurrently sessions_session_id_idx on sessions (session_id);
