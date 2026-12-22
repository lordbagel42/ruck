// Marks Slackbot's "an app took over your slash command" DMs as read and silences them

import { definePlugin, type Message } from 'taut'

const SENDERS = ['USLACKBOT', 'USLACK']

const COMMAND_TAKEN_OVER = new RegExp(
  [
    '^Your workspace has been using `(/[^`]+)` to kick off certain actions with (.+)\\. ',
    'Recently,? (.+) was installed to (.+) with the same command\\. ',
    "Now,? when people enter `(/[^`]+)`, it(?:'|\u2019|&#39;)ll run the action set up by (.+)\\. ",
    'You can learn more about <https://slack\\.com/help/articles/201259356-Slash-commands-in-Slack\\|managing app installation settings> in the Help Cent(?:er|re)\\.$',
  ].join('')
)

type Notice = Pick<Message, 'text'> & {
  user?: string
  subtype?: string
  bot?: string
  app?: string
  bot_id?: string
  app_id?: string
  thread?: string
  thread_ts?: string
  ts: string
}

function isCommandNotice(notice: Notice): boolean {
  if (!SENDERS.includes(notice.user ?? '')) return false
  // Custom responses, reminders and apps that post as Slackbot all set one of these.
  if (notice.subtype || notice.bot || notice.app) return false
  if (notice.bot_id || notice.app_id) return false
  const thread = notice.thread ?? notice.thread_ts
  if (thread && thread !== notice.ts) return false
  const match = COMMAND_TAKEN_OVER.exec(notice.text)
  // The command is named twice and so is the new app, and they must agree.
  return !!match && match[1] === match[5] && match[3] === match[6]
}

export default definePlugin({
  name: 'Shut Up Slackbot',
  description:
    'Marks Slackbot\'s "an app took over your slash command" DMs as read and silences them',
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'Messages',
  enabledByDefault: true,
  slack: ['conversations.history', 'conversations.mark'],

  start(taut) {
    /** Marks a DM as read where every unread message in it is such a notice. */
    const check = async (channel: string) => {
      const dm = taut.channels.get(channel)
      if (!dm?.unread) return
      const { messages = [], has_more } = await taut.slack<{
        messages?: Notice[]
        has_more?: boolean
      }>('conversations.history', { channel, oldest: dm.lastRead, limit: 100 })
      const unread = messages.filter((it) => +it.ts > +dm.lastRead)
      if (!has_more && unread.length && unread.every(isCommandNotice))
        taut.markRead(channel)
    }

    const isDm = (channel: string) =>
      SENDERS.includes(taut.channels.get(channel)?.user ?? '')

    taut.notifications.allow(
      (message) => !(isDm(message.channel) && isCommandNotice(message))
    )
    taut.on('message', (message) => {
      if (isDm(message.channel) && isCommandNotice(message))
        return check(message.channel)
    })
    // Notices that arrived while Ruck was closed.
    taut.on('ready', async () => {
      for (const { id, kind } of taut.channels.all())
        if (kind === 'dm' && isDm(id)) await check(id).catch(() => {})
    })
  },
})
