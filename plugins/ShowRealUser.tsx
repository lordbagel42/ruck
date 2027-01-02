// Shows the user who sent a message via a bot like at-channel

import { definePlugin, type Message } from 'taut'

const HACK_CLUB = ['E09V59WQY1E', 'T0266FRGM']

/** Trusted Hack Club bots that post for someone, and the field where each records who. */
const RELAY_BOTS: Record<string, string> = {
  B08G06U6SJG: 'source_user_id', // at-channel
  B0AL9MCCBJL: 'source_user_id', // Prometheus
  B09QQ24JRL1: 'poster', // Slack Extra
  B0BJDMND6HX: 'source_user_id', // bChannel
  B0BEYA2UKPZ: 'source_user_id', // Ping Bot
  B0BJB280JP8: 'source_user_id', // nChannel
  B07KBDVFXJP: 'source_user_id', // shroud
  B0B4KEDP7BL: 'source_user_id', // shroud (demo)
  B091HC53AR2: 'source_user_id', // fraudpheus
  B0BK89Z1E3H: 'source_user_id', // nemo
  B0BQFDMCL0H: 'source_user_id', // nemo (dev)
  B0APKS1DZAQ: 'source_user_id', // forge
  B0AJHVBLHUN: 'source_user_id', // izie's pet
  B0BTRCXG41E: 'source_user_id', // heidi the helper (nephthys)
  B0CCSENECFJ: 'source_user_id', // Ben Dixon
}

const DAY = 24 * 60 * 60 * 1000

type Metadata = Message['metadata']

export default definePlugin({
  name: 'Show Real User',
  description: 'Shows the user who sent a message via a bot like at-channel',
  authors: ['<@U06UYA5GMB5|Jeremy>'],
  category: 'Messages',
  enabledByDefault: true,
  slack: ['conversations.replies'],

  start(taut) {
    /** `channel:ts` to the sender, or an empty text where the bot named nobody. */
    const senders = taut.cache<string>('senders', { ttl: 30 * DAY, max: 5000 })
    const asked = new Set<string>()
    let timer = 0

    const read = (metadata: Metadata, field: string) => {
      const user = metadata?.event_payload?.[field]
      return typeof user === 'string' && /^[UW][A-Z0-9]+$/.test(user)
        ? user
        : ''
    }

    /** New messages come without metadata, so this asks for it once. */
    const look = async ({ channel, ts }: Message, field: string) => {
      const key = `${channel}:${ts}`
      if (asked.has(key)) return
      asked.add(key)
      const { messages } = await taut.slack<{
        messages?: { ts: string; metadata?: Metadata }[]
      }>('conversations.replies', {
        channel,
        ts,
        limit: 1,
        inclusive: true,
        include_all_metadata: true,
      })
      const found = messages?.find((message) => message.ts === ts)
      const user = read(found?.metadata, field)
      senders.set(key, user)
      // Several answers arrive together.
      if (user && !timer) timer = setTimeout(show, 100)
    }
    const show = () => {
      timer = 0
      taut.refresh()
    }

    taut.messages.decorate((message) => {
      const field = RELAY_BOTS[message.bot ?? '']
      if (!field || !HACK_CLUB.includes(taut.team().id)) return
      const user = message.metadata
        ? read(message.metadata, field)
        : senders.get(`${message.channel}:${message.ts}`)
      if (user === undefined) look(message, field).catch(() => {})
      return user ? { user } : null
    })
  },
})
