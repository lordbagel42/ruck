// Adds a button to hide your typing indicator, so others can't see when you're typing

import { definePlugin } from 'taut'

export default definePlugin({
  name: 'Silent Typing',
  description:
    "Adds a button to hide your typing indicator, so others can't see when you're typing",
  authors: [
    '<@U06UYA5GMB5|Jeremy>',
    '<@U080A3QP42C|Rowan>',
    '<@U01D9DWGEB0|Ani>',
  ],
  category: 'Message Box',

  start(taut) {
    const silenced = new Set<string>()

    taut.composer.onTyping(({ channel }) => !silenced.has(channel ?? ''))

    taut.composer.button({
      label: ({ channel }) =>
        silenced.has(channel ?? '')
          ? 'Show typing in this chat'
          : 'Hide typing in this chat',
      icon: ({ channel }) =>
        silenced.has(channel ?? '') ? 'bell-off' : 'bell',
      active: ({ channel }) => silenced.has(channel ?? ''),
      run({ channel = '' }) {
        if (!silenced.delete(channel)) silenced.add(channel)
        taut.redraw()
      },
    })
  },
})
