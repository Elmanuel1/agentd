-- No foreign key cascades, so a stray `DELETE FROM organizations` fails on the first row that still names the
-- organization instead of removing everything under it. `not valid`, as V30 added them: no table is
-- scanned, and every write after this is checked. Each constraint is dropped if it exists and added again, so the
-- migration can run again.
set local lock_timeout = '5s';

alter table workspaces drop constraint if exists workspaces_org_fk;
alter table workspaces add constraint workspaces_org_fk
    foreign key (org_id) references organizations not valid;
alter table environments drop constraint if exists environments_org_fk;
alter table environments add constraint environments_org_fk
    foreign key (org_id) references organizations not valid;
alter table admin_keys drop constraint if exists admin_keys_org_fk;
alter table admin_keys add constraint admin_keys_org_fk
    foreign key (org_id) references organizations not valid;
alter table api_keys drop constraint if exists api_keys_org_fk;
alter table api_keys add constraint api_keys_org_fk
    foreign key (org_id) references organizations not valid;
alter table environment_keys drop constraint if exists environment_keys_org_fk;
alter table environment_keys add constraint environment_keys_org_fk
    foreign key (org_id) references organizations not valid;
alter table work_items drop constraint if exists work_items_org_fk;
alter table work_items add constraint work_items_org_fk
    foreign key (org_id) references organizations not valid;
