// Adds "Join channel" to the right-click menu of channels you're not in

import { definePlugin } from 'taut'

export default definePlugin({
  name: 'Quick Join',
  description:
    'Adds "Join channel" to the right-click menu of channels you\'re not in',
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'App',
  slack: ['conversations.join'],

  start(taut) {
    taut.channels.menu({
      label: 'Join channel',
      when: ({ kind, isMember, isArchived }) =>
        kind === 'public' && !isMember && !isArchived,
      run: ({ id }) => taut.join(id),
    })
  },
})
