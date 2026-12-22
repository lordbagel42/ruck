// Makes Slack links at the start of your messages invisible, like a forwarded message

import { definePlugin } from 'taut'

/** A word joiner, which shows as nothing. */
const NOTHING = '\u2060'
const LINK = /^\s*<(https?:\/\/[^|>\s]+)(?:\|([^>]*))?>/
const SLACK_HOST = /^https?:\/\/(?:app|files)\.slack\.com(?:[/?#]|$)/i
const SLACK_PAGE =
  /^https?:\/\/(?:[\w-]+\.)*slack\.com\/(?:archives|files|docs|team|shortcuts|huddle)\//i

export default definePlugin({
  name: 'Invisible Forward',
  description:
    'Makes Slack links at the start of your messages invisible, like a forwarded message',
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U07FXPUDYDC|Cyril>'],
  category: 'Message Box',

  start(taut) {
    taut.composer.onSend((text) => {
      let rest = text
      let hidden = ''
      for (;;) {
        const link = LINK.exec(rest)
        const bare = !link && /^\s*(https?:\/\/[^\s<>|]+)(?=\s|$)/.exec(rest)
        const [all, url = '', label] = link || bare || []
        if (!all) break
        const isSlack = SLACK_HOST.test(url) || SLACK_PAGE.test(url)
        // A link written as "." is hidden even if it does not go to Slack.
        if (label !== '.' && !(isSlack && (!label || label === url))) break
        hidden += `<${url}|${NOTHING}>`
        rest = rest.slice(all.length)
      }
      return hidden ? hidden + rest.trimStart() : null
    })
  },
})
