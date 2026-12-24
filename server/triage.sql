-- One atomic migration for existing and new reports. Null priority means unrated.
alter table reports
  add column if not exists priority text check (priority in ('P0','P1','P2','P3','P4')),
  add column if not exists status text not null default 'open'
    check (status in ('open','in_progress','resolved','closed')),
  add column if not exists assignee text,
  add column if not exists revision integer not null default 0,
  add column if not exists history jsonb not null default '[]';
