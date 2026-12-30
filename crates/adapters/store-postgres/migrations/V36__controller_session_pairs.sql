-- The egress proxy controller maps a sandbox's session id to its workspace and environment. A
-- deployment grants its read-only role SELECT on this view and nothing on sessions, so the role sees
-- only these three columns. agentd never reads it.
set local lock_timeout = '5s';

create view controller_session_pairs as
select session_id, workspace_id, doc->>'environment_id' as environment_id
from sessions;
