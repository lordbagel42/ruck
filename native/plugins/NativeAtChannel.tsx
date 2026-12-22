// Sends @channel and @here through at-channel where you can't ping yourself

import { definePlugin, type Message } from 'taut'

const APP = 'A08FPGU02A2'
const MEMBER = 'U08G06U8PS8'
const BOT = 'B08G06U6SJG'
/** Slack's name for the right to use @channel and @here. */
const AT_CHANNEL = 'CAN_AT_CHANNEL'
/** at-channel usually answers in half a second. */
const PATIENCE = 10_000
const REMEMBER = 30 * 24 * 60 * 60 * 1000

type Pending = { text: string; timer: number }

export default definePlugin({
  name: 'Native At Channel',
  description:
    "Sends @channel and @here through at-channel where you can't ping yourself",
  authors: ['<@U06UYA5GMB5|Jeremy>'],
  category: 'Message Box',
  hackClubOnly: true,
  slack: [
    'permissions/info',
    'channels/membership',
    'conversations.replies',
    'chat.command',
    'apps.actions.v2.execute',
    'views.submit',
  ],

  start(taut) {
    /** `channel:ts` and who sent that ping. */
    const senders = taut.cache<string>('senders', { ttl: REMEMBER, max: 5000 })
    /** Channels where the user cannot ping and at-channel can. */
    const relayed = new Map<string, boolean>()
    const checking = new Set<string>()
    const pending = new Map<string, Pending>()

    const check = async (id: string) => {
      const channel = taut.channels.get(id)
      if (!channel || checking.has(id)) return
      if (channel.kind !== 'public' && channel.kind !== 'private') return
      checking.add(id)
      try {
        const { allowed = [] } = await taut.slack<{ allowed?: string[] }>(
          'permissions/info',
          {
            user_id: taut.me(),
            permissions: [AT_CHANNEL],
            channel_id: id,
          }
        )
        let relay = !allowed.includes(AT_CHANNEL)
        // at-channel hears commands in a private channel only where it is a member.
        if (relay && channel.kind === 'private') {
          const { members = [] } = await taut.slack<{ members?: string[] }>(
            'channels/membership',
            { channel: id, users: [MEMBER], as_admin: false }
          )
          relay = members.includes(MEMBER)
        }
        relayed.set(id, relay)
      } catch {
        // Slack gets the message as it is. The next visit asks again.
        checking.delete(id)
      }
    }
    const { channel: first } = taut.channels.current()
    if (first) check(first)
    taut.on('open', ({ channel }) => {
      if (channel) check(channel)
    })

    const giveUp = (channel: string) => {
      const sent = pending.get(channel)
      if (!sent) return
      clearTimeout(sent.timer)
      pending.delete(channel)
      taut.composer.fill({ channel }, sent.text)
      taut.toast('at-channel did not send your message.')
    }

    taut.composer.onSend((text, outgoing) => {
      const { channel, thread, files, scheduled, command } = outgoing
      const kind = /<!(channel|here)(?:\|[^>]*)?>/.exec(text)?.[1]
      if (!kind || !channel || !relayed.get(channel)) return
      // at-channel writes only in the channel itself, and a command carries no files.
      if (thread || files || scheduled || command) return
      if (pending.has(channel)) return
      const timer = setTimeout(() => giveUp(channel), PATIENCE)
      pending.set(channel, { text, timer })
      taut
        .slack('chat.command', {
          channel,
          command: `/${kind}`,
          disp: `/${kind}`,
          app_id: APP,
          text,
          blocks: [taut.richText(text)],
          client_token: `web-${Date.now()}`,
        })
        .catch(() => giveUp(channel))
      return true
    })

    /** Asks once who sent a ping. New messages can come without their metadata. */
    const asked = new Set<string>()
    const learn = async ({ channel, ts, metadata }: Message) => {
      const key = `${channel}:${ts}`
      if (senders.get(key) !== undefined || asked.has(key)) return
      asked.add(key)
      let found = metadata
      if (!found) {
        const { messages = [] } = await taut.slack<{ messages?: Message[] }>(
          'conversations.replies',
          {
            channel,
            ts,
            limit: 1,
            inclusive: true,
            include_all_metadata: true,
          }
        )
        found = messages.find((it) => it.ts === ts)?.metadata
      }
      senders.set(key, String(found?.event_payload.source_user_id ?? ''))
    }
    const senderOf = ({ channel, ts }: Message) =>
      senders.get(`${channel}:${ts}`)

    taut.on('message', async (message) => {
      if (message.bot !== BOT && message.app !== APP) return
      const { channel } = message
      if (message.ephemeral) {
        // It says this when it cannot ping.
        if (/^:tw_warning:/.test(message.text)) giveUp(channel)
        return
      }
      await learn(message).catch(() => {})
      const sent = pending.get(channel)
      // Someone else can ping at the same moment.
      if (sent && (senderOf(message) || taut.me()) === taut.me()) {
        clearTimeout(sent.timer)
        pending.delete(channel)
      }
    })

    const isMine = (message: Message) => {
      if (message.bot !== BOT) return false
      learn(message).catch(() => {})
      return senderOf(message) === taut.me()
    }
    const run = (action: string, message: Message, token: string) =>
      taut
        .slack('apps.actions.v2.execute', {
          action_id: action,
          app_id: APP,
          context: { channel_id: message.channel, message_ts: message.ts },
          client_token: token,
        })
        .catch(() => taut.toast('at-channel did not answer.'))

    /** The edits that wait for at-channel's dialog, which nobody sees. */
    const edits = new Map<string, string>()
    taut.on('view_opened', async (event) => {
      const text = edits.get(event.client_token)
      if (text === undefined) return
      edits.delete(event.client_token)
      await taut.slack('views.submit', {
        client_token: `web-${Date.now()}`,
        view_id: event.view_id,
        state: {
          values: {
            message: {
              message_input: {
                type: 'rich_text_input',
                rich_text_value: taut.richText(text),
              },
            },
          },
        },
      })
    })
    const edit = (message: Message, text: string) => {
      const token = `web-${Date.now()}`
      edits.set(token, text)
      setTimeout(() => {
        if (edits.delete(token))
          taut.toast('at-channel did not change your message.')
      }, PATIENCE)
      return run('8573908295398', message, token)
    }

    taut.messages.action({
      label: 'Edit your ping',
      icon: 'edit',
      when: isMine,
      run: (message) =>
        taut.modal.open({
          title: 'Edit your ping',
          submit: 'Save',
          render: () => (
            <input key="text" value={message.text} lines={6} autofocus />
          ),
          onSubmit: ({ text = '' }) => {
            if (text.trim() && text !== message.text) edit(message, text)
          },
        }),
    })
    taut.messages.action({
      label: 'Delete your ping',
      icon: 'trash',
      when: isMine,
      run: (message) =>
        taut.modal.open({
          title: 'Delete your ping?',
          submit: 'Delete',
          danger: true,
          render: () => <text wrap>This cannot be undone.</text>,
          onSubmit: () => {
            run('8584016357748', message, `web-${Date.now()}`)
          },
        }),
    })
  },
})
