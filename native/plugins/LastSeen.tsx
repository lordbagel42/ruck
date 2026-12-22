// Shows on someone's profile when they were last seen

import { definePlugin, opt } from 'taut'

const MINUTE = 60 * 1000
const HOUR = 60 * MINUTE
const DAY = 24 * HOUR
/** Slack allows about 20 searches in a minute. */
const SEARCHES = 15

function ago(at: number): string {
  const elapsed = Date.now() - at
  for (const [unit, size] of [
    ['day', DAY],
    ['hour', HOUR],
    ['minute', MINUTE],
  ] as const) {
    const count = Math.floor(elapsed / size)
    if (count === 1 && unit === 'day') return 'yesterday'
    if (count >= 1) return `${count} ${unit}${count === 1 ? '' : 's'} ago`
  }
  return 'just now'
}

export default definePlugin({
  name: 'Last Seen',
  description: "Shows on someone's profile when they were last seen",
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'People',
  slack: ['search.modules.messages'],
  config: {
    searchMessages: opt(true, 'Finds their latest message with Slack search'),
    watchActivity: opt(
      true,
      'Tracks messages, reactions and typing seen while Taut Native is open'
    ),
  },

  start(taut) {
    const { searchMessages, watchActivity } = taut.config
    /** When each person last did something, in milliseconds. */
    const seen = taut.cache<number>('seen', { ttl: 365 * DAY })
    /** When each person last wrote, or 0. */
    const wrote = taut.cache<number>('messages', { ttl: 6 * HOUR })

    if (watchActivity) {
      const now = (user?: string) => user && seen.set(user, Date.now())
      taut.on('message', ({ user, bot, app }) => !bot && !app && now(user))
      taut.on('reaction', ({ user }) => now(user))
      taut.on('typing', ({ user }) => now(user))
      // A person who goes away was not there a moment ago, so only active counts.
      taut.on('presence', ({ users, active }) => active && users.forEach(now))
    }

    const asked = new Set<string>()
    let searches: number[] = []
    const search = async (user: string) => {
      searches = searches.filter((at) => Date.now() - at < MINUTE)
      if (asked.has(user) || searches.length >= SEARCHES) return
      asked.add(user)
      searches.push(Date.now())
      const found = await taut.slack<{
        items?: { messages?: { ts?: string }[] }[]
      }>('search.modules.messages', {
        module: 'messages',
        query: `from:<@${user}>`,
        sort: 'timestamp',
        sort_dir: 'desc',
        count: 1,
        page: 1,
        extra_message_data: 1,
        no_user_profile: 1,
        search_context: 'desktop_messages_tab',
      })
      const ts = found.items?.[0]?.messages?.[0]?.ts
      wrote.set(user, Number(ts ?? 0) * 1000)
      asked.delete(user)
      taut.redraw()
    }

    taut.members.profile(({ id, isBot }) => {
      if (isBot || id === taut.me() || taut.users.isActive(id)) return
      const message = wrote.get(id)
      if (searchMessages && message === undefined) search(id).catch(() => {})
      const at = Math.max(seen.get(id) ?? 0, message ?? 0)
      if (!at) return
      return (
        <text color="text-secondary" help={new Date(at).toLocaleString()}>
          Last seen {ago(at)}
        </text>
      )
    })
  },
})
