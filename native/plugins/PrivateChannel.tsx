// Names private channels that you are not in, from the flaron index

import { definePlugin, opt } from 'taut'

const FLARON = 'https://flaron.halceon.dev'
const EXPORT_TTL = 6 * 60 * 60 * 1000
/** After this, Slack and flaron get another chance to say what a channel is. */
const CONFIRMED_TTL = 24 * 60 * 60 * 1000
/** Index entries that one search may ask flaron about. */
const MAX_LOOKUPS = 5
const MIN_NAME = 3
const TYPING_PAUSE = 400
/** Slack gets this long to load a channel before flaron is asked about it. */
const SLACK_FIRST = 2000
const CHANNEL_ID = /^[CG][A-Z0-9]{8,}$/

type Entry = { name: string; before?: string[] }
/** `created` comes only with public channels, which Slack finds itself. */
type Found = { id?: string; name?: string; created?: number }
type Exported = Record<
  string,
  { latest?: string; private?: boolean; history?: { name?: string }[] }
>

export default definePlugin({
  name: 'Private Channel',
  description:
    "Lets you see and mention private channels you aren't in (uses the <https://flaron.halceon.dev|flaron> index)",
  authors: ['<@U06UYA5GMB5|Jeremy>'],
  category: 'App',
  hackClubOnly: true,
  hosts: ['flaron.halceon.dev'],
  config: {
    adminKey: opt.secret('flaron admin key, to index every channel in flaron'),
  },

  start(taut) {
    const key = taut.config.adminKey.trim()
    /** Names that flaron's export gave. It can be wrong about which channels are private. */
    const index = new Map<string, Entry>(taut.storage.get('index', []))
    /** Private channels that flaron named one by one. */
    const confirmed = taut.cache<string>('confirmed', {
      ttl: CONFIRMED_TTL,
      max: 2000,
    })
    const localNames = taut.storage.get<Record<string, string>>(
      'localNames',
      {}
    )
    /** Channels without a name that this session met. */
    const met = new Set<string>()
    const waiting = new Set<string>()
    const asked = new Set<string>()
    const askedNames = new Set<string>()
    /** The names that a search can find. */
    const known = new Map<string, string>()

    const ask = async (path: string): Promise<Found | null> => {
      const answer = await taut.fetch(`${FLARON}/${path}`)
      return answer.ok ? await answer.json<Found>() : null
    }

    const confirm = (id: string, name: string) => {
      confirmed.set(id, name)
      known.set(id, name)
      taut.refresh()
    }

    /** Asks flaron what a channel is. A request that failed can run again later. */
    const lookUp = async (id: string) => {
      if (asked.has(id)) return
      asked.add(id)
      try {
        const found = await ask(`cid/${id}`)
        if (found && 'created' in found) index.delete(id)
        else if (found?.name) confirm(id, found.name)
      } catch {
        setTimeout(() => asked.delete(id), 60_000)
      }
    }

    let query = ''
    /** Finds what the user types, when the typing stops. */
    const search = async (name: string) => {
      const rank = ({ name: now, before = [] }: Entry) => {
        const names = [now, ...before].map((it) => it.toLowerCase())
        if (names.includes(name)) return 0
        if (names.some((it) => it.startsWith(name))) return 1
        return names.some((it) => it.includes(name)) ? 2 : 3
      }
      const candidates = [...index]
        .filter(([id]) => !asked.has(id) && !taut.channels.get(id))
        .map(([id, entry]) => ({ id, entry, rank: rank(entry) }))
        .filter((it) => it.rank < 3)
        .sort(
          (a, b) => a.rank - b.rank || a.entry.name.length - b.entry.name.length
        )
      await Promise.all(
        candidates.slice(0, MAX_LOOKUPS).map(({ id }) => lookUp(id))
      )
      if (candidates.length || name.length < MIN_NAME || askedNames.has(name))
        return
      askedNames.add(name)
      const found = await ask(`cname/${encodeURIComponent(name)}`)
      if (found?.id && found.name && !('created' in found))
        confirm(found.id, found.name)
    }

    taut.channels.missing((id) => {
      if (!CHANNEL_ID.test(id)) return
      met.add(id)
      const name = confirmed.get(id)
      if (name) known.set(id, name)
      else if (!waiting.has(id)) {
        waiting.add(id)
        setTimeout(() => {
          if (!taut.channels.get(id)) lookUp(id)
        }, SLACK_FIRST)
      }
      return localNames[id] ?? name ?? index.get(id)?.name ?? id
    })

    taut.channels.find((text) => {
      const typed = text.trim().replace(/^#/, '')
      if (CHANNEL_ID.test(typed)) {
        if (taut.channels.get(typed)) return null
        lookUp(typed)
        return [
          {
            id: typed,
            name: localNames[typed] ?? confirmed.get(typed) ?? typed,
          },
        ]
      }
      const name = typed.toLowerCase()
      if (!name) return null
      if (name !== query) {
        query = name
        setTimeout(() => {
          if (query === name) search(name).catch(() => {})
        }, TYPING_PAUSE)
      }
      const names = { ...Object.fromEntries(known), ...localNames }
      return Object.entries(names)
        .filter(([, it]) => it.toLowerCase().includes(name))
        .map(([id, name]) => ({ id, name }))
    })

    const setLocalName = (id: string, text: string) => {
      const name = text.trim()
      if (name === (localNames[id] ?? '')) return
      if (name) localNames[id] = name
      else delete localNames[id]
      taut.storage.set('localNames', localNames)
      taut.refresh()
    }

    taut.settings.panel(() => {
      const ids = [...new Set([...Object.keys(localNames), ...met])]
      if (!ids.length) {
        return (
          <text color="text-secondary" wrap>
            Channels that Slack does not show you appear here, so you can give
            them a name that only you see.
          </text>
        )
      }
      return (
        <col gap={8} w="full">
          <text weight={700}>Local names</text>
          {ids.slice(0, 50).map((id) => (
            <row key={id} gap={12} align="center" w="full">
              <row grow={1} w={0} gap={4} align="center">
                <icon name="lock" size={16} color="text-secondary" />
                <text truncate>
                  {confirmed.get(id) ?? index.get(id)?.name ?? id}
                </text>
              </row>
              <row grow={1} w={0}>
                <input
                  key={id}
                  value={localNames[id]}
                  placeholder="Only you see it"
                  onSubmit={({ text }) => setLocalName(id, text)}
                  onBlur={({ text }) => setLocalName(id, text)}
                />
              </row>
            </row>
          ))}
        </col>
      )
    })

    const loadExport = async () => {
      const answer = await taut.fetch(`${FLARON}/admin/export`, {
        headers: { 'x-admin-key': key },
      })
      if (!answer.ok) throw new Error(`flaron answered ${answer.status}`)
      for (const [id, item] of Object.entries(await answer.json<Exported>())) {
        if (!item?.latest || item.private !== true) continue
        const before = (item.history ?? [])
          .map((it) => it?.name)
          .filter((it): it is string => !!it && it !== item.latest)
        index.set(id, { name: item.latest, before })
      }
      taut.storage.set('index', [...index])
      taut.storage.set('indexedAt', Date.now())
      taut.refresh()
    }
    if (key && Date.now() - taut.storage.get('indexedAt', 0) > EXPORT_TTL)
      loadExport().catch((error) => console.warn(String(error)))
  },
})
