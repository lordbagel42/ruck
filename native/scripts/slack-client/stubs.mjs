const MOCK = 'http://127.0.0.1:4040',
  ME = 'U0ME',
  TEAM = 'T0MOCK0001'
const call = (method, args = {}) =>
  fetch(`${MOCK}/api/${method}`, {
    method: 'POST',
    headers: {
      cookie: 'd=xoxd-mock-' + ME,
      authorization: 'Bearer xoxc-mock-' + ME,
      'content-type': 'application/x-www-form-urlencoded',
    },
    body: new URLSearchParams({ token: 'xoxc-mock-' + ME, ...args }),
  }).then((r) => r.json())
const boot = await call('client.userBoot')
const team = {
  ...boot.team,
  id: TEAM,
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
  prefs: {},
  onboarding_channel_id: null,
  date_create: 1700000000,
  limit_ts: 0,
  sso_provider: {},
  pay_prod_cur: '',
  enterprise_id: null,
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
  emoji_mode: 'default',
  emoji_use: '{}',
  all_notifications_prefs: '{}',
  sidebar_theme: 'default',
  ia_slackbot_survey_timestamp_48h: 0,
  tab_ui_return_selects: true,
  client_dark_mode: 'dark',
}
const channel = (c) => ({
  ...c,
  context_team_id: TEAM,
  updated: 1700000000000,
  properties: {},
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
const user = (u) => ({
  ...u,
  team_id: TEAM,
  profile: { ...u.profile, team: TEAM, avatar_hash: 'm' + u.id.toLowerCase() },
})
const all = [...boot.channels, ...boot.ims]
const users = (await call('users.list')).members.map(user)
const nav = []
const pick = (list, body) => {
  const wanted = Object.keys(body.updated_ids ?? body.updated_channels ?? {})
  const ids = wanted.length ? wanted : (body.ids ?? [])
  const results = list.filter((x) => ids.includes(x.id))
  return {
    ok: true,
    results,
    failed_ids: ids.filter((id) => !results.some((x) => x.id === id)),
    pending_ids: [],
    member_ids: ids.filter((id) => all.some((c) => c.id === id)),
  }
}
const emoji = Object.entries((await call('emoji.list')).emoji).map(
  ([name, value]) => ({ name, value, updated: 1 })
)
const sections = (await call('users.channelSections.list')).channel_sections
sections.push({
  channel_section_id: 'S5',
  type: 'recent_apps',
  name: '',
  emoji: '',
  channel_ids_page: { channel_ids: ['D0009'], count: 1 },
})
const match = (q, ...texts) =>
  texts.some((t) => (t ?? '').toLowerCase().includes((q ?? '').toLowerCase()))
export default {
  flannel(what, body) {
    switch (what) {
      case 'users/info':
        return pick(users, body)
      case 'users/list':
        return { ok: true, results: users, next_marker: '' }
      case 'users/search':
        return {
          ok: true,
          results: users.filter((u) => match(body.query, u.name, u.real_name)),
        }
      case 'users/counts':
        return {
          ok: true,
          counts: {
            everyone: users.length,
            people: users.filter((u) => !u.is_bot).length,
          },
          api: { ok: true },
        }
      case 'channels/info':
        return pick(all.map(channel), body)
      case 'channels/search':
        return {
          ok: true,
          results: all.map(channel).filter((c) => match(body.query, c.name)),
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
  'api.getFlannelHttpUrl': () => ({
    ok: true,
    url: `https://edgeapi.slack.com/cache/${TEAM}`,
    ttl_seconds: 86400,
  }),
  'client.getWebSocketURL': () => ({
    ok: true,
    primary_websocket_url: 'wss://wss-primary.slack.com/',
    fallback_websocket_url: 'wss://wss-backup.slack.com/',
    ttl_seconds: 86400,
    routing_context: TEAM,
  }),
  'conversations.genericInfo': (_, form) => {
    const ids = Object.keys(JSON.parse(form.updated_channels ?? '{}'))
    return {
      ok: true,
      channels: all.map(channel).filter((c) => ids.includes(c.id)),
      unchanged_channel_ids: [],
    }
  },
  'users.channelSections.list': () => ({
    ok: true,
    channel_sections: sections,
    last_updated: 1,
    count: sections.length,
    cursor: '',
  }),
  'users.prefs.get': () => ({ ok: true, prefs }),
  'drafts.list': () => ({ ok: true, drafts: [], has_more: false }),
  'bookmarks.list': () => ({ ok: true, bookmarks: [] }),
  'megaphone.notifications.list': () => ({ ok: true, notifications: {} }),
  'aiApps.list': () => ({ ok: true, apps: [] }),
  'functions.workflows.list': () => ({ ok: true, workflows: [] }),
  'files.collections.list': () => ({ ok: true, collections: [] }),

  'client.init': () => ({
    ok: true,
    self: { ...user(boot.self), prefs, created: 1700000000 },
    team,
    teams: [team],
    prefs,
    slack_route: TEAM,
    accept_tos_url: null,
    is_europe: false,
    workspaces: [team],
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
  'client.channels': () => ({
    ok: true,
    channels: {
      channels: boot.channels
        .filter((c) => c.is_member !== false && !c.is_mpim)
        .map(channel),
      ims: boot.ims.map(channel),
      mpims: boot.channels.filter((c) => c.is_mpim).map(channel),
      is_open: all.map((c) => c.id),
    },
    sections: {
      channel_sections: sections.map((s) => ({
        ...s,
        channel_ids: (s.channel_ids_page?.channel_ids ?? []).filter((id) =>
          all.some((c) => c.id === id && (c.is_im || c.is_member !== false))
        ),
        channel_ids_page: undefined,
      })),
      entities: [],
    },
  }),
  // Counts that land before the channels mark the conversations as missing, and the sidebar then fails.
  'client.counts': async (real) => {
    await new Promise((r) => setTimeout(r, 1500))
    return real
  },
  'client.extras': () => ({
    ok: true,
    subteams: [],
    misc: {},
    stats: {},
    features: {},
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
  'experiments.getByUser': () => ({ ok: true, assignments: {} }),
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
