import fs from 'node:fs'

const MOCK = process.env.MOCK ?? 'http://127.0.0.1:4040',
  ME = 'U0ME',
  TEAM = 'T0MOCK0001'
const plain = 'xoxc-mock-' + ME
const ask = (method, args, token) =>
  fetch(`${MOCK}/api/${method}`, {
    method: 'POST',
    headers: {
      cookie: 'd=xoxd-mock-' + ME,
      // The client did not ask this.
      'x-mock-unseen': '1',
      authorization: 'Bearer ' + token,
      'content-type': 'application/x-www-form-urlencoded',
    },
    body: new URLSearchParams({ token, ...args }),
  }).then((r) => r.json())
async function call(method, args = {}) {
  const whole = process.env.ENTERPRISE && 'xoxc-mock-org-' + ME
  const answer = await ask(method, args, whole || plain)
  return whole && !answer.ok ? ask(method, args, plain) : answer
}
const boot = await call('client.init')
const team = {
  ...boot.team,
  url: 'https://test-workspace.slack.com/',
  email_domain: '',
  plan: 'plus',
  icon: {
    image_default: true,
    image_34:
      'https://a.slack-edge.com/80588/img/avatars-teams/ava_0001-34.png',
    image_68:
      'https://a.slack-edge.com/80588/img/avatars-teams/ava_0001-68.png',
  },
  avatar_base_url: 'https://ca.slack-edge.com/',
  is_verified: false,
  prefs: boot.team.prefs,
  onboarding_channel_id: null,
  date_create: 1700000000,
  limit_ts: 0,
  sso_provider: {},
  pay_prod_cur: '',
  enterprise_id: boot.team.enterprise_id ?? null,
}
const prefs = {
  ...boot.prefs,
  onboarding_complete: true,
  onboarding_cancelled: true,
  seen_welcome_2: true,
  tz: 'America/New_York',
  locale: 'en-US',
  color_names_in_list: true,
  display_real_names_override: 0,
  messages_theme: 'default',
  theme: '',
  time24: false,
  expand_inline_imgs: true,
  expand_internal_inline_imgs: true,
  expand_non_media_attachments: true,
  expand_snippets: true,
  emoji_mode: 'default',
  emoji_use: boot.prefs?.emoji_use ?? '{}',
  all_notifications_prefs: '{}',
  sidebar_theme: 'default',
  ia_slackbot_survey_timestamp_48h: 0,
  tab_ui_return_selects: true,
  client_dark_mode: 'dark',
}
const listed = (await call('client.channels')).channels
const channel = (c) => ({
  ...c,
  context_team_id: TEAM,
  updated: 1700000000000,
  properties: c.properties ?? {},
  unlinked: 0,
  is_channel: !c.is_im && !c.is_mpim,
  is_group: false,
  is_open: true,
  topic: c.topic ?? { value: '', creator: '', last_set: 0 },
  purpose: c.purpose ?? { value: '', creator: '', last_set: 0 },
  shared_team_ids: [TEAM],
  pending_shared: [],
  pending_connected_team_ids: [],
  previous_names: [],
})
const all = [...listed.channels, ...listed.ims, ...listed.mpims]
const users = (await call('users.list')).members
const { usergroups } = await call('usergroups.list', { include_users: true })
const emoji = Object.entries((await call('emoji.list')).emoji).map(
  ([name, value]) => ({ name, value, updated: 1 })
)
export default {
  // Answers for what the mock's own lookup service does not know.
  edge(what, body) {
    switch (what) {
      case 'users/counts':
        return {
          ok: true,
          counts: {
            everyone: users.length,
            people: users.filter((u) => !u.is_bot).length,
          },
          api: { ok: true },
        }
      case 'channels/membership':
        return { ok: true, channel: body.channel, non_members: [] }
      case 'emojis/info':
        return {
          ok: true,
          results: emoji.filter((e) =>
            Object.keys(body.updated_ids ?? {}).includes(e.name)
          ),
          failed_ids: [],
          pending_ids: [],
        }
      case 'emojis/list':
      case 'emojis/search':
        return { ok: true, results: emoji }
      case 'permissions/info':
        return {
          ok: true,
          permissions: Object.fromEntries(
            (body.permissions ?? []).map((p) => [
              p,
              { is_permitted: true, has_permission: true },
            ])
          ),
          results: (body.permissions ?? []).map((p) => ({
            id: p,
            permission: p,
            is_permitted: true,
          })),
        }
      default:
        return { ok: true, results: [], empty: true }
    }
  },
  'conversations.genericInfo': (_, form) => {
    const ids = Object.keys(JSON.parse(form.updated_channels ?? '{}'))
    return {
      ok: true,
      channels: all.map(channel).filter((c) => ids.includes(c.id)),
      unchanged_channel_ids: [],
    }
  },
  // The status dialog breaks without these.
  'calendar.getInstalledCalendars': () => {
    const none = { is_installed: false, is_manageable_by_user: false }
    return { ok: true, gcal: none, ocal: none }
  },
  'users.prefs.get': () => ({ ok: true, prefs }),
  'users.emailtoken.get': () => ({ ok: true, email_forwarding_addresses: [] }),
  'users.emailVerificationStatus.get': () => ({ ok: true, emails: [] }),
  'emails.info': () => ({ ok: true, emails: [] }),
  'signin.findWorkspaces': () => ({
    ok: true,
    currentTeams: [],
    currentOrgs: [],
  }),
  'drafts.list': () => ({ ok: true, drafts: [], has_more: false }),
  'bookmarks.list': () => ({ ok: true, bookmarks: [] }),
  'megaphone.notifications.list': () => ({ ok: true, notifications: {} }),
  'aiApps.list': () => ({ ok: true, apps: [] }),
  'functions.workflows.list': () => ({ ok: true, workflows: [] }),
  'files.open': () => ({
    ok: true,
    viewers: [],
    should_subscribe_and_ping: true,
  }),

  'client.init': () => ({
    ok: true,
    self: { ...boot.self, prefs, created: 1700000000 },
    team,
    teams: [team],
    prefs,
    slack_route: boot.slack_route ?? TEAM,
    accept_tos_url: null,
    is_europe: false,
    workspaces: boot.workspaces ?? [team],
    default_workspace: TEAM,
    translations_cache_ts: 0,
    app_commands_cache_ts: 0,
    emoji_cache_ts: '0',
    cache_ts_version: 'v2',
    mobile_app_requires_upgrade: {},
    starred: [],
    links: { domains_ts: 1 },
    subteams: { self: [] },
    dnd: { dnd_enabled: false },
    account_types: {},
    channels_priority: {},
    read_only_channels: [],
    non_threadable_channels: [],
    thread_only_channels: [],
    can_manage_shared_channels: true,
    ims: [],
    channels: [],
    is_open: all.map((c) => c.id),
  }),
  'client.channels': (real) => {
    for (const kind of ['channels', 'ims', 'mpims'])
      real.channels[kind] = real.channels[kind].map(channel)
    return real
  },
  // Counts that land before the channels mark the conversations as missing, and the sidebar then fails.
  'client.counts': async (real) => {
    await new Promise((r) => setTimeout(r, 1500))
    return real
  },
  'client.extras': () => ({
    ok: true,
    subteams: usergroups,
    misc: {},
    stats: {},
    features: {},
    team_prefs: {
      toplevel_prefs: {
        ...boot.team.prefs,
        allow_lists: 'full',
        allow_spaceship: 'full',
        canvas_version_history_enabled: true,
      },
    },
  }),
  'conversations.view': async (_, form) => {
    const h = await call('conversations.history', {
      channel: form.channel ?? 'C0001GENERAL',
      limit: '50',
    })
    return {
      ok: true,
      channel: channel(
        all.find((c) => c.id === (form.channel ?? 'C0001GENERAL'))
      ),
      history: {
        ok: true,
        messages: h.messages,
        has_more: h.has_more,
        pin_count: 0,
        channel_actions_ts: null,
        channel_actions_count: 0,
      },
      users,
      bots: [],
      emojis: {},
      group: channel(
        all.find((c) => c.id === (form.channel ?? 'C0001GENERAL'))
      ),
    }
  },
  // `EXPERIMENTS=external_huddles,other` turns parts on that Slack still tries out. The name of a
  // JSON file, `{name: {group}}`, gives the client the parts that a real person has.
  'experiments.getByUser': () => {
    const chosen = process.env.EXPERIMENTS ?? ''
    const groups = chosen.endsWith('.json')
      ? Object.entries(JSON.parse(fs.readFileSync(chosen, 'utf8')))
      : chosen
          .split(',')
          .filter(Boolean)
          .map((name) => [name, { group: 'on' }])
    return {
      ok: true,
      assignments: Object.fromEntries(
        groups.map(([name, { group }], id) => [
          name,
          {
            experiment_id: String(id + 1),
            type: 'user',
            group,
            trigger: 'finished',
            schedule_ts: 1,
            log_exposures: false,
            exposure_id: 0,
          },
        ])
      ),
    }
  },
  'api.features': () => ({ ok: true, features: {} }),
  'features.access.policies.list': () => ({ ok: true, feature_policies: {} }),
  'client.shouldReload': () => ({
    ok: true,
    client_min_version: 0,
    client_min_build_version: 0,
    recommended_build_version: 0,
    build_manifest_last_modified: 0,
    should_reload: false,
    should_fetch_new_service_worker: false,
  }),
  'team.info': () => ({ ok: true, team, teams: [team], missing: [] }),
  'users.list': () => ({
    ok: true,
    members: users,
    results: users,
    response_metadata: {},
  }),
  'users.info': (_, form) => ({
    ok: true,
    results: users,
    users,
    missing: [],
    failed_ids: [],
  }),
}
