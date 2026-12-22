// Randomizes file names before uploading to prevent metadata leakage

import { definePlugin } from 'taut'

const CHARACTERS = 'abcdefghijklmnopqrstuvwxyz0123456789'

export default definePlugin({
  name: 'Anonymize Filenames',
  description:
    'Randomizes file names before uploading to prevent metadata leakage',
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'Message Box',

  start(taut) {
    taut.composer.onUpload((name) => {
      const dot = name.lastIndexOf('.')
      let random = ''
      while (random.length < 7)
        random += CHARACTERS[Math.floor(Math.random() * CHARACTERS.length)]
      return dot > 0 ? random + name.slice(dot) : random
    })
  },
})
