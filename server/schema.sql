-- Apply triage.sql after this file. The Worker also applies it on first admin list or edit.
-- One run of the app.
create table if not exists sessions (
  id uuid primary key,
  app text not null,
  version text not null,
  platform text not null,
  first_seen timestamptz not null default now(),
  last_seen timestamptz not null default now()
);

-- What happened in it. `data` is the rest of the entry, see `crates/slack/src/trace.rs`.
create table if not exists entries (
  session uuid not null references sessions on delete cascade,
  seq bigint not null,
  at timestamptz not null,
  kind text not null,
  data jsonb not null,
  primary key (session, seq)
);
create index if not exists entries_at on entries (at);
create index if not exists entries_kind_at on entries (kind, at);

-- Bug reports. Their entries are in `entries`, by session and time.
create table if not exists reports (
  id uuid primary key,
  session uuid not null references sessions,
  received timestamptz not null default now(),
  description text not null,
  page jsonb not null,
  element jsonb,
  screenshot boolean not null,
  since timestamptz not null,
  until timestamptz not null,
  cut boolean not null
);
-- The SHA-256 of the key that the device sent, in hex, and when Amp was told of the report.
alter table reports add column if not exists reporter text;
alter table reports add column if not exists called timestamptz;
-- The state of the app at the click, `Snapshot` in `trace.rs`. Older builds send none.
alter table reports add column if not exists snapshot jsonb;

-- The devices whose reports start an agent and whose traces the server takes. `scripts/ruck trust`
-- adds the one that sent a report. Each also has a file `devices/{reporter}` in the bucket.
create table if not exists reporters (
  reporter text primary key,
  added timestamptz not null default now()
);
