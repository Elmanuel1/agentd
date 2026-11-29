-- One row that Debezium's heartbeat action query upserts. The table is in the publication, so the
-- replication slot advances while the captured tables are idle and other databases on the
-- instance write WAL. agentd never reads or writes it.
set local lock_timeout = '5s';

create table debezium_heartbeat (
    id smallint    primary key,
    ts timestamptz not null
);
