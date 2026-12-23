// Logs who did what in a huddle, including mutes and settings changes

import { definePlugin, type Huddle, type HuddleChange, opt } from 'taut'

/** A part of a line: text, a person or an emoji. */
type Part = string | { user: string } | { emoji: string }
type Entry = { id: number; user?: string; parts: Part[]; at: number }
type Backgrounds = {
  categories?: { id: string; name?: string }[]
  backgrounds?: { id: string; name?: string; category_id?: string }[]
}

const MAX_ENTRIES = 500
/** After a new language, Slack stops the transcription and starts it again. */
const LANGUAGE_CHANGE_MS = 10_000
/** The transcription can stop before the news of the language arrives. */
const STATUS_WAIT_MS = 3_000

const languages: Record<string, string> = {
  de: 'German',
  en: 'English',
  es: 'Spanish',
  fr: 'French',
  hi: 'Hindi',
  it: 'Italian',
  ja: 'Japanese',
  ko: 'Korean',
  pt: 'Portuguese',
  zh: 'Chinese',
}
const languageName = (code: string) => {
  const [language = '', region] = code.split('-')
  const name = languages[language]
  return name ? (region ? `${name} (${region})` : name) : code
}

export default definePlugin({
  name: 'Huddle Activity',
  description:
    'Logs who did what in a huddle, including mutes and settings changes',
  authors: ['<@U09KKMHLS15|Izie>', '<@U06UYA5GMB5|Jeremy>'],
  category: 'People',
  enabledByDefault: true,
  slack: ['huddles.listBackgrounds'],
  config: {
    toasts: opt.choice('all', 'Which toasts to show', [
      { value: 'all', label: 'Everything' },
      { value: 'mutes', label: 'Only mutes' },
      { value: 'none', label: 'None' },
    ]),
  },

  start(taut) {
    let entries: Entry[] = []
    let count = 0
    let themes: Promise<Backgrounds> | undefined
    let languageAt = 0

    const nameOf = (user: string) => taut.users.get(user)?.name ?? 'Someone'
    const plain = (part: Part) =>
      typeof part === 'string'
        ? part
        : 'user' in part
          ? nameOf(part.user)
          : `:${part.emoji}:`

    const log = (
      user: string | undefined,
      parts: Part[],
      { toast, at = Date.now() }: { toast?: 'mute' | 'other'; at?: number } = {}
    ) => {
      entries.push({ id: ++count, user, parts, at })
      entries.sort((a, b) => a.at - b.at || a.id - b.id)
      if (entries.length > MAX_ENTRIES) entries.shift()
      taut.redraw()
      const { toasts } = taut.config
      if (!toast || user === taut.me() || toasts === 'none') return
      if (toasts === 'mutes' && toast !== 'mute') return
      const text = parts.map(plain).join('')
      taut.toast(user ? `${nameOf(user)} ${text}` : text)
    }

    const themeName = async (id: string) => {
      themes ??= taut.slack<Backgrounds>('huddles.listBackgrounds')
      try {
        const { backgrounds, categories } = await themes
        const theme = backgrounds?.find((it) => it.id === id)
        return (
          theme?.name ||
          categories?.find((it) => it.id === theme?.category_id)?.name
        )
      } catch {
        // The next change asks again.
        themes = undefined
      }
    }

    const statuses = (
      before: Record<string, string>,
      after: Record<string, string>,
      lines: Record<string, string>
    ) => {
      for (const [user, status] of Object.entries(after))
        if (before[user] !== status && lines[status])
          log(user, [lines[status]], { toast: 'other' })
    }

    const roomChanged = (
      by: string | undefined,
      before: Huddle,
      now: Huddle
    ) => {
      const change = (text: string, at?: number) =>
        log(by, [by ? text : `Someone ${text}`], { toast: 'other', at })

      if (now.language && now.language !== before.language) {
        languageAt = Date.now()
        change(`changed the huddle language to ${languageName(now.language)}.`)
      }
      if (now.topic !== before.topic)
        change(
          now.topic
            ? `renamed the huddle to "${now.topic}".`
            : 'removed the huddle name.'
        )
      if (now.theme !== before.theme) {
        const at = Date.now()
        themeName(now.theme).then((theme) => {
          if (taut.huddle.current()?.id !== now.id) return
          change(`changed the huddle theme${theme ? ` to ${theme}` : ''}.`, at)
        })
      }
      statuses(before.invites, now.invites, {
        pending: 'was invited to the huddle.',
        declined: 'declined the invite.',
      })
      statuses(before.knocks, now.knocks, {
        pending: 'asked to join.',
        accepted: 'was let in.',
      })
      for (const user of now.sharing)
        if (!before.sharing.includes(user))
          log(user, ['started screen sharing.'])
      for (const user of before.sharing)
        if (!now.sharing.includes(user)) log(user, ['stopped screen sharing.'])
    }

    const transcription = ({
      on,
      language,
      at,
    }: Extract<HuddleChange, { type: 'transcription' }>) => {
      const heard = Date.now()
      setTimeout(() => {
        if (Math.abs(heard - languageAt) < LANGUAGE_CHANGE_MS) return
        const where = language ? ` in ${languageName(language)}` : ''
        const text = on
          ? `Transcription started${where}.`
          : 'Transcription stopped.'
        log(undefined, [text], { toast: 'other', at: at || heard })
      }, STATUS_WAIT_MS)
    }

    taut.on('huddle', (change) => {
      switch (change.type) {
        case 'enter':
          entries = []
          return taut.redraw()
        case 'join':
          return log(change.user, ['joined the huddle.'])
        case 'leave':
          return log(change.user, ['left the huddle.'])
        case 'room':
          return roomChanged(change.by, change.before, change.now)
        case 'mute':
          return log(
            change.by,
            change.user === taut.me()
              ? ['muted you.']
              : ['muted ', { user: change.user }, '.'],
            { toast: 'mute' }
          )
        case 'kick':
          return log(change.by, [
            'removed ',
            { user: change.user },
            ' from the huddle.',
          ])
        case 'reaction':
          return log(change.user, ['reacted', { emoji: change.emoji }])
        case 'sticker':
          if (change.emoji === 'raised_hand')
            return log(change.user, ['raised a hand.'])
          return
        case 'transcription':
          return transcription(change)
      }
    })

    const words = (parts: Part[]) => {
      const emoji = parts.find(
        (part) => typeof part === 'object' && 'emoji' in part
      )
      const text = parts
        .filter((part) => part !== emoji)
        .map(plain)
        .join('')
      return (
        <row align="center" gap={4}>
          <text color="text-secondary" wrap shrink>
            {text}
          </text>
          {emoji && (
            <emoji name={(emoji as { emoji: string }).emoji} size={20} />
          )}
        </row>
      )
    }
    const line = (entry: Entry) => (
      <row key={entry.id} gap={8} px={16} py={8} w="full">
        {entry.user ? <avatar user={entry.user} size={36} /> : <box w={36} />}
        <col grow={1} shrink>
          {entry.user && (
            <text weight={700} color="strong" truncate>
              {nameOf(entry.user)}
            </text>
          )}
          {words(entry.parts)}
        </col>
      </row>
    )

    taut.huddle.tab('Activity', () =>
      entries.length ? (
        <col w="full" py={8}>
          {entries.map(line)}
        </col>
      ) : (
        <col w="full" pad={16}>
          <text color="text-secondary" wrap>
            What people do in the huddle shows here.
          </text>
        </col>
      )
    )
  },
})
