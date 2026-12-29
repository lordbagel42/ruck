// Adds buttons to open a member in Hack Club tools

import { definePlugin, opt } from 'taut'

const TOOLS: Record<string, { label: string; url: string }> = {
  identity: {
    label: 'Identity',
    url: 'https://auth.hackclub.com/backend/identities?search={id}',
  },
  telescreen: {
    label: 'Telescreen',
    url: 'https://telescreen.hackclub.com/subjects/{id}',
  },
  joe: {
    label: 'Joe',
    url: 'https://joe.fraud.hackclub.com/profile/{id}',
  },
  fireEngine: {
    label: 'Fire Engine',
    url: 'https://nemo.hackclub.com/fd/members/{id}',
  },
  slackAdmin: {
    label: 'Slack Admin',
    url: 'https://app.slack.com/manage/E09V59WQY1E/people/{id}',
  },
  attend: {
    label: 'Attend',
    url: 'https://attend.hackclub.com/admin/users?search={id}&role=&commit=Search',
  },
}

/** Reads the name of a tool above, or `HCB https://example.com/users/{id}`. */
function toolOf(line: string) {
  const own = /^(.+?)\s+(https?:\/\/\S*\{id\}\S*)$/.exec(line.trim())
  if (own) return [{ label: own[1] ?? '', url: own[2] ?? '' }]
  return TOOLS[line.trim()] ?? []
}

export default definePlugin({
  name: 'Admin Backend',
  description: 'Adds buttons to open a member in Hack Club tools',
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'People',
  hackClubOnly: true,
  config: {
    tools: opt.list(
      ['identity', 'telescreen', 'slackAdmin'],
      `Tools in the profile menu, in order: ${Object.keys(TOOLS).join(', ')}, or your own as "HCB https://example.com/users/{id}"`
    ),
  },

  start(taut) {
    for (const { label, url } of taut.config.tools.flatMap(toolOf)) {
      taut.members.menu({
        label: `Open in ${label}`,
        when: (user) => !user.isBot,
        run: ({ id }) => taut.openUrl(url.replaceAll('{id}', id)),
      })
    }
  },
})
