// Leaves apps, and optionally guests, out of the channel header's member count

import { definePlugin, opt } from 'taut'

const HOUR = 60 * 60 * 1000
/** Larger channels keep Slack's count, because Slack lists only 1000 members at a time. */
const MAX_MEMBERS = 5000
const MAX_UNKNOWN = 200

export default definePlugin({
  name: 'Human Count',
  description:
    "Leaves apps, and optionally guests, out of the channel header's member count",
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'People',
  config: {
    excludeGuests: opt(false, 'Also leave out guests'),
  },

  start(taut) {
    type Counts = { apps: string[]; guests: string[]; members: number }
    const counts = taut.cache<Counts>('counts', { ttl: HOUR, max: 200 })
    const asked = new Set<string>()

    const count = async (channel: string) => {
      const members: string[] = []
      let cursor = ''
      do {
        const page = await taut.slack<{
          members: string[]
          response_metadata?: { next_cursor?: string }
        }>('conversations.members', { channel, limit: 1000, cursor })
        members.push(...page.members)
        cursor = page.response_metadata?.next_cursor ?? ''
      } while (cursor)

      const known = new Map(taut.users.all().map((user) => [user.id, user]))
      const unknown = members.filter((id) => !known.has(id))
      // The app loads the people it is asked about. A large channel would load thousands.
      if (unknown.length && unknown.length <= MAX_UNKNOWN) {
        unknown.map(taut.users.get)
        await new Promise((done) => setTimeout(() => done(null), 3000))
        for (const id of unknown) {
          const user = taut.users.get(id)
          if (user) known.set(id, user)
        }
      }
      const people = members.flatMap((id) => known.get(id) ?? [])
      counts.set(channel, {
        members: members.length,
        apps: people.filter((user) => user.isBot).map((user) => user.id),
        guests: people
          .filter((user) => user.isGuest && !user.isBot)
          .map((user) => user.id),
      })
      taut.refresh()
    }

    taut.channels.count(({ id, kind, members = 0 }) => {
      if (kind === 'dm' || kind === 'group' || members > MAX_MEMBERS) return
      const known = counts.get(id)
      if (known) {
        const guests = taut.config.excludeGuests ? known.guests.length : 0
        return (members || known.members) - known.apps.length - guests
      }
      if (!asked.has(id)) {
        asked.add(id)
        count(id).catch(() => {})
      }
    })
  },
})
