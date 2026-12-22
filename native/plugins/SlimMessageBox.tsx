// Fits the message box on one line and hides the buttons you don't use

import { definePlugin, opt } from 'taut'

export default definePlugin({
  name: 'Slim Message Box',
  description:
    "Fits the message box on one line and hides the buttons you don't use",
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'Message Box',
  config: {
    oneLineLayout: opt(
      true,
      'Puts the buttons beside the message when they fit, instead of on a row below it'
    ),
    showFormattingToggle: opt(
      true,
      'The "Aa" button, which shows and hides the formatting bar'
    ),
    showEmojiPicker: opt(true, 'The emoji button'),
    showMentionButton: opt(false, 'The "@" button, which types "@"'),
    showVideoButton: opt(false, 'The button that records a video clip'),
    showAudioButton: opt(true, 'The button that records an audio clip'),
    showSlashButton: opt(false, 'The "/" button, which types "/"'),
    broadcast: opt.choice(
      'button',
      'Where "Also send to channel" goes in threads',
      [
        { value: 'button', label: 'A toolbar button' },
        { value: 'checkbox', label: 'A checkbox' },
        { value: 'hidden', label: 'Hidden' },
      ]
    ),
  },

  start(taut) {
    const { config } = taut
    const buttons = {
      formatting: config.showFormattingToggle,
      emoji: config.showEmojiPicker,
      mention: config.showMentionButton,
      video: config.showVideoButton,
      audio: config.showAudioButton,
      slash: config.showSlashButton,
    }
    taut.set('composer.slim', config.oneLineLayout)
    taut.set(
      'composer.hidden',
      Object.entries(buttons).flatMap(([name, shown]) => (shown ? [] : name))
    )
    taut.set('composer.broadcast', config.broadcast)
  },
})
