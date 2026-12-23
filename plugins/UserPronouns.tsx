// Shows people's pronouns next to the timestamp on their messages

import { definePlugin } from 'taut'

const MAX_LENGTH = 40

export default definePlugin({
  name: 'User Pronouns',
  description:
    "Shows people's pronouns next to the timestamp on their messages",
  authors: ['<@U06UYA5GMB5|Jeremy>'],
  category: 'Messages',
  enabledByDefault: true,

  start(taut) {
    taut.messages.decorate(({ user, bot }) => {
      if (!user || bot || user === 'USLACKBOT') return
      const pronouns = taut.users.get(user)?.pronouns.replace(/\s+/g, ' ')
      if (!pronouns) return null
      const text = pronouns.trim().slice(0, MAX_LENGTH)
      return { tag: { text, afterTime: true } }
    })
  },
})
