// Underlines people who aren't IDV eligible in red, and IDV over 18 in orange

import { type Color, definePlugin, opt } from 'taut'

const CHECK = 'https://identity.hackclub.com/api/external/check?slack_id='
const MINUTE = 60 * 1000

type Status = 'eligible' | 'over_18' | 'unverified'

export default definePlugin({
  name: 'IDV Status',
  description:
    "Underlines people who aren't IDV eligible in red, and IDV over 18 in orange",
  authors: ['<@U08PUHSMW4V|Sahil>', '<@U080A3QP42C|Rowan>'],
  category: 'People',
  hackClubOnly: true,
  hosts: ['identity.hackclub.com'],
  config: {
    unverifiedColor: opt.color(
      '#e01e5a',
      'Underline for users who are not verified'
    ),
    over18Color: opt.color(
      '#d97706',
      'Underline for users verified as over 18',
      { label: 'Over 18 color' }
    ),
  },

  start(taut) {
    const { unverifiedColor, over18Color } = taut.config
    const verified = taut.cache<Status>('verified', {
      ttl: 24 * 60 * MINUTE,
      max: 5000,
    })
    // Someone who verifies must not wait a day to see it.
    const recent = taut.cache<Status>('recent', { ttl: 10 * MINUTE, max: 5000 })
    const asked = new Set<string>()
    let timer = 0

    const check = async (user: string) => {
      if (asked.has(user)) return
      asked.add(user)
      try {
        const answer = await taut.fetch(CHECK + user)
        if (!answer.ok) return
        const { result } = await answer.json<{ result: string }>()
        if (result === 'verified_eligible') verified.set(user, 'eligible')
        else if (result === 'verified_but_over_18')
          verified.set(user, 'over_18')
        else recent.set(user, 'unverified')
        asked.delete(user)
        // A page of messages asks about many people at once.
        if (result !== 'verified_eligible' && !timer)
          timer = setTimeout(() => {
            timer = 0
            taut.refresh()
          }, 200)
      } catch {
        // The next start asks again.
      }
    }

    taut.messages.decorate(({ user, bot }) => {
      if (!user || bot || !/^[UW]/.test(user) || user === 'USLACKBOT') return
      const status = verified.get(user) ?? recent.get(user)
      if (!status) check(user)
      if (status === 'unverified')
        return { underline: unverifiedColor as Color }
      if (status === 'over_18') return { underline: over18Color as Color }
    })
  },
})
