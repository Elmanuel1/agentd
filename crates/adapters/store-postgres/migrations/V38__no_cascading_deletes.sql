-- No foreign key cascades: an organization delete removes each of its rows by an explicit statement in its own
-- transaction (`agentd organization delete`), so a stray `DELETE FROM organizations` fails on the first row that
-- still names the organization instead of removing everything under it. `not valid`, as V30 added them: no table is
-- scanned, and every write after this is checked.
set local lock_timeout = '5s';

alter table workspaces drop constraint workspaces_org_fk;
alter table workspaces add constraint workspaces_org_fk
    foreign key (org_id) references organizations not valid;
alter table environments drop constraint environments_org_fk;
alter table environments add constraint environments_org_fk
    foreign key (org_id) references organizations not valid;
alter table admin_keys drop constraint admin_keys_org_fk;
alter table admin_keys add constraint admin_keys_org_fk
    foreign key (org_id) references organizations not valid;
alter table api_keys drop constraint api_keys_org_fk;
alter table api_keys add constraint api_keys_org_fk
    foreign key (org_id) references organizations not valid;
alter table environment_keys drop constraint environment_keys_org_fk;
alter table environment_keys add constraint environment_keys_org_fk
    foreign key (org_id) references organizations not valid;
alter table work_items drop constraint work_items_org_fk;
alter table work_items add constraint work_items_org_fk
    foreign key (org_id) references organizations not valid;
