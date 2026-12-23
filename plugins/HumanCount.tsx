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
    /** `total` is what Slack's header showed then. */
    type Counts = { people: number; guests: number; total: number }
    const counts = taut.cache<Counts>('people', { ttl: HOUR, max: 200 })
    const asked = new Set<string>()

    const count = async (channel: string, total: number) => {
      const found = await taut.slack<{ counts: Partial<Counts> }>(
        'users/counts',
        { channel, as_admin: false }
      )
      const { people, guests = 0 } = found.counts
      if (people === undefined) return
      counts.set(channel, { people, guests, total })
      taut.refresh()
    }

    taut.channels.count(({ id, kind, members = 0 }) => {
      if (kind === 'dm' || kind === 'group') return
      const known = counts.get(id)
      if (known) {
        // Somebody came or left since then.
        const change = members && known.total ? members - known.total : 0
        const guests = taut.config.excludeGuests ? known.guests : 0
        return Math.max(0, known.people + change - guests)
      }
      if (!asked.has(id)) {
        asked.add(id)
        count(id, members).catch(() => {})
      }
    })
  },
})
