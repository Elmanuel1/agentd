-- An application's records of its end users. A profile belongs to one organization, so its id works in every
-- workspace of it, and the organization cannot be deleted while it has one.
-- Not tracked: a delete must leave no copy of the person's details, and the change feed and history would keep one.
set local lock_timeout = '5s';

create table if not exists user_profiles (
    org_id          text        not null references organizations,
    user_profile_id text        not null,
    name            text,
    created_at      timestamptz not null,
    doc             jsonb       not null,
    primary key (org_id, user_profile_id)
);
create index if not exists user_profiles_org_created_idx
    on user_profiles (org_id, created_at desc, user_profile_id desc);
