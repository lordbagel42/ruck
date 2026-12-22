// Shows the bot used to send a user message

import { definePlugin, opt } from 'taut'

const MCP_FOOTER = /^Sent using\s+<@([UW][A-Z0-9]+)>$/

export default definePlugin({
  name: 'Show Sending Bot',
  description: 'Shows the bot used to send a user message',
  authors: ['<@U06UYA5GMB5|Jeremy>'],
  category: 'Messages',
  enabledByDefault: true,
  config: {
    hideMcpFooter: opt(
      true,
      'Hide the "Sent using" footer on messages sent through an MCP app',
      { label: 'Hide MCP footer' }
    ),
  },

  start(taut) {
    taut.messages.decorate((message) => {
      // An app that posts under its own name needs no badge.
      const sender = taut.users.get(message.user ?? '')
      if (!sender || sender.isBot || sender.id === 'USLACKBOT') return
      if (message.bot) {
        const name = message.appName ?? message.username
        if (!name && !message.botIcon) return
        return { badge: { image: message.botIcon, label: name ?? 'An app' } }
      }
      // An MCP app posts as the person, and only the footer names it.
      const app = MCP_FOOTER.exec(message.footer?.trim() ?? '')?.[1]
      const bot = app && message.app ? taut.users.get(app) : null
      if (!bot?.isBot) return
      return {
        badge: { user: bot.id, label: bot.name },
        hideFooter: taut.config.hideMcpFooter,
      }
    })
  },
})
