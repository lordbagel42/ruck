// Leaves apps, and optionally guests, out of the channel header's member count

import { definePlugin, opt } from 'taut'

const HOUR = 60 * 60 * 1000

export default definePlugin({
  name: 'Human Count',
  description:
    "Leaves apps, and optionally guests, out of the channel header's member count",
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'People',
  slack: ['users/counts'],
  config: {
    excludeGuests: opt(false, 'Also leave out guests'),
  },

  start(taut) {
    /** `total` is what Slack's header showed when it was asked. */
    type Counts = { people: number; guests: number; total: number }
    const counts = taut.cache<Counts>('people.v2', { ttl: HOUR, max: 200 })
    const asked = new Set<string>()
    const stale = new Set<string>()

    const forget = (channel: string) => {
      stale.add(channel)
      asked.delete(channel)
    }
    taut.on('member_joined_channel', ({ channel }) => forget(channel))
    taut.on('member_left_channel', ({ channel }) => forget(channel))

    const count = async (channel: string, total: number) => {
      try {
        const found = await taut.slack<{ counts: Partial<Counts> }>(
          'users/counts',
          { channel, as_admin: false }
        )
        const { people, guests = 0 } = found.counts
        if (people === undefined) return
        counts.set(channel, { people, guests, total })
        stale.delete(channel)
        taut.refresh()
      } finally {
        asked.delete(channel)
      }
    }

    taut.channels.count(({ id, kind, members = 0 }) => {
      if (kind === 'dm' || kind === 'group') return
      const known = counts.get(id)
      if (known && !stale.has(id)) {
        const guests = taut.config.excludeGuests ? known.guests : 0
        const total = members || known.total
        if (!total) return Math.max(0, known.people - guests)
        // Somebody came or left since then.
        const change = known.total ? total - known.total : 0
        if (total !== known.total) counts.set(id, { ...known, total })
        return Math.max(0, known.people + change - guests)
      }
      if (!asked.has(id)) {
        asked.add(id)
        count(id, members).catch(() => {})
      }
    })
  },
})
