// Masks words you choose in messages, only on your screen

import { definePlugin, opt } from 'taut'

export default definePlugin({
  name: 'Censorship',
  description: 'Masks words you choose in messages, only on your screen',
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'Fun',
  config: {
    terms: opt.list(
      ['job', 'employment'],
      'Whole words or phrases to mask, case-insensitive'
    ),
    style: opt.choice('stars', 'How a masked word looks', [
      { value: 'stars', label: 'Stars (****)' },
      { value: 'hashtags', label: 'Hashtags (####)' },
      { value: 'blocks', label: 'Blocks (████)' },
      { value: 'custom', label: 'Custom, the replacement below' },
    ]),
    replacement: opt(
      'uwu',
      'Shown in place of each masked word when the style is custom'
    ),
    keepFirstLetter: opt(false, 'Leave the first letter of each word showing'),
    keepLastLetter: opt(false, 'Leave the last letter of each word showing'),
  },

  start(taut) {
    const { terms, style, replacement, keepFirstLetter, keepLastLetter } =
      taut.config
    const characters = { stars: '*', hashtags: '#', blocks: '█' }
    taut.messages.replace([
      {
        words: terms,
        with: style === 'custom' ? replacement : characters[style],
        each: style !== 'custom',
        keepFirst: keepFirstLetter,
        keepLast: keepLastLetter,
      },
    ])
  },
})
