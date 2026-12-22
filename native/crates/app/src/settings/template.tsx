// Taut starts this file again each time you save it.
// taut.d.ts, in the same folder, documents everything that a plugin can do.

import { definePlugin, opt } from 'taut'

export default definePlugin({
  name: 'My plugin',
  description: 'Marks messages that ask something',
  authors: ['Me'],
  category: 'Messages',
  config: {
    label: opt('Question', 'What the mark says'),
  },

  start(taut) {
    taut.messages.decorate((message) => {
      if (!message.text.trim().endsWith('?')) return
      return { tag: { text: taut.config.label, color: 'orange' } }
    })
  },
})
