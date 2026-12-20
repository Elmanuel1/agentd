-- Webhook endpoints and their signing secrets, made by `agentd webhook-endpoints`. An endpoint belongs to one
-- organization for its whole life: nothing updates `org_id`. No key cascades: deleting an endpoint deletes its
-- deliveries and secrets explicitly, in one transaction.
-- Both tables are tracked: each write records its writer and each delete is announced, so the change feed carries
-- who created, disabled or deleted an endpoint, and who added or deleted a secret.
-- Every statement can run again on a database that already has its result.
set local lock_timeout = '5s';

create table if not exists webhook_endpoints (
    endpoint_id text        primary key,
    org_id      text        not null references organizations,
    url         text        not null,
    enabled     boolean     not null default true,
    created_at  timestamptz not null default now(),
    actor       text        not null,
    request_id  text
);
alter table webhook_endpoints replica identity full;
-- One endpoint per URL in an organization, so no URL is sent each event twice. It also serves the lookups by
-- organization.
create unique index if not exists webhook_endpoints_org_url_idx on webhook_endpoints (org_id, url);

-- Each delivery to an endpoint carries one signature per secret. Each value is AES-256-GCM under a single-use key
-- derived from a master key (`AGENTD_SECRET_KEYS`) and the row's salt, bound to its endpoint and secret ids, as
-- `vault_secrets` seals a credential's.
create table if not exists webhook_endpoint_secrets (
    secret_id    text        primary key,
    endpoint_id  text        not null references webhook_endpoints,
    key_id       text        not null,
    salt         bytea       not null check (octet_length(salt) = 32),
    sealed_value bytea       not null check (octet_length(sealed_value) >= 28),
    created_at   timestamptz not null default now(),
    actor        text        not null,
    request_id   text
);
alter table webhook_endpoint_secrets replica identity full;
create index if not exists webhook_endpoint_secrets_endpoint_idx on webhook_endpoint_secrets (endpoint_id);

create or replace trigger webhook_endpoints_history_stamp before insert or update on webhook_endpoints
    for each row execute function history_stamp();
create or replace trigger webhook_endpoints_history_deleted before delete on webhook_endpoints
    for each row execute function history_deleted();
create or replace trigger webhook_endpoint_secrets_history_stamp before insert or update on webhook_endpoint_secrets
    for each row execute function history_stamp();
create or replace trigger webhook_endpoint_secrets_history_deleted before delete on webhook_endpoint_secrets
    for each row execute function history_deleted();

-- A change to an endpoint or its secrets names the endpoint on `agentd_webhook_endpoints` when it commits, so each
-- replica lets its copy go at once.
create or replace function webhook_endpoint_changed() returns trigger language plpgsql as $$
begin
    perform pg_notify('agentd_webhook_endpoints', coalesce(new.endpoint_id, old.endpoint_id));
    return null;
end $$;
create or replace trigger webhook_endpoints_changed after insert or update or delete on webhook_endpoints
    for each row execute function webhook_endpoint_changed();
create or replace trigger webhook_endpoint_secrets_changed after insert or update or delete on webhook_endpoint_secrets
    for each row execute function webhook_endpoint_changed();

-- Each delivery names an endpoint that exists. `not valid`: rows written before this migration,
-- under `AGENTD_WEBHOOK_ENDPOINTS`, are not checked; every write after it is.
alter table webhook_deliveries drop constraint if exists webhook_deliveries_endpoint_fk;
alter table webhook_deliveries add constraint webhook_deliveries_endpoint_fk
    foreign key (endpoint_key) references webhook_endpoints (endpoint_id) not valid;
