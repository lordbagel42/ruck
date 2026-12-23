// Sets you out of office or away on a weekly schedule

import { definePlugin, opt } from 'taut'

const DAYS = ['sun', 'mon', 'tue', 'wed', 'thu', 'fri', 'sat'] as const
const DAY_NAMES = [
  'Sunday',
  'Monday',
  'Tuesday',
  'Wednesday',
  'Thursday',
  'Friday',
  'Saturday',
]
type Day = (typeof DAYS)[number]
/** One that ends before it starts ends on the next day. */
type Window = { days: Day[]; start: string; end: string }
type Kind = 'outOfOffice' | 'away'
type Status = { text: string; emoji: string }

/** What the plugin set, to undo it later. */
type Held = {
  /** When the window ends. */
  until: number
  since: number
  previous?: Status & { until: number }
  status?: Status
  reply?: string
  pause?: boolean
  snoozed?: boolean
}
type State = {
  held: Partial<Record<Kind, Held>>
  /** The user changed it by hand in a window, so it stays as it is until then. */
  handsOff: Partial<Record<Kind, number>>
}

const MINUTE = 60_000
const DAY = 24 * 60 * MINUTE
const TICK = 30_000
/** A change takes a moment to come back from Slack. */
const SETTLE = MINUTE
/** Slack's clock ends the status, and it can differ from this one. */
const SKEW = 5 * MINUTE
/** Slack's own status with this name also sends the automatic reply. */
const OUT = 'Out of office'
const STATUS_MAX = 100
const REPLY_MAX = 200
const TIME = /^([01]?\d|2[0-3]):[0-5]\d$/

const minutes = (time: string) => {
  const [hours = 0, rest = 0] = time.split(':').map(Number)
  return hours * 60 + rest
}

/** The runs of a window around a time on the user's clock. */
function runsAround({ days, start, end }: Window, wall: number) {
  const today = Math.floor(wall / DAY) * DAY
  const from = minutes(start)
  const to = minutes(end)
  return [-DAY, 0, DAY]
    .map((offset) => today + offset)
    .filter((day) => {
      const number = (Math.floor(day / DAY) + 4) % 7
      return days.some((it) => DAYS.indexOf(it) === number)
    })
    .map((day) => ({
      start: day + from * MINUTE,
      end: day + to * MINUTE + (to <= from ? DAY : 0),
    }))
}

/** When the window that is on now ends. Windows that touch count as one, up to a week. */
function endOf(windows: Window[], wall: number): number | null {
  let end = 0
  const extend = (at: number) => {
    const before = end
    for (const window of windows)
      for (const run of runsAround(window, at))
        if (run.start <= at && at <= run.end && run.end > end)
          if (run.end > wall) end = run.end
    return end > before
  }
  if (!extend(wall)) return null
  while (end < wall + 7 * DAY && extend(end));
  return Math.min(end, wall + 7 * DAY)
}

export default definePlugin({
  name: 'Office Hours',
  description: 'Sets you out of office or away on a weekly schedule',
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'People',
  slack: [
    'users.profile.get',
    'users.profile.set',
    'presence.set',
    'dnd.info',
    'dnd.setSnooze',
    'dnd.endSnooze',
  ],
  config: {
    pauseNotifications: opt(
      false,
      'While out of office, until your status is cleared'
    ),
  },

  start(taut) {
    const { storage, config } = taut
    const windows: Record<Kind, Window[]> = {
      outOfOffice: storage.get('outOfOffice', []),
      away: storage.get('away', []),
    }
    let status = storage.get<Status>('status', {
      text: OUT,
      emoji: 'no_entry',
    })
    let reply = storage.get('reply', '')

    // ---- what Slack has ----

    /** What this plugin or another client set since the start. */
    let away: boolean | undefined
    taut.on('manual_presence_change', (event) => {
      away = event.presence === 'away'
    })
    const profile = async () => {
      const { profile } = await taut.slack('users.profile.get', {
        user: taut.me(),
      })
      return {
        text: String(profile.status_text ?? ''),
        emoji: String(profile.status_emoji ?? '').replace(/^:|:$/g, ''),
        until: Number(profile.status_expiration ?? 0) * 1000,
        out: profile.status_text_canonical === OUT,
      }
    }
    const isSet = async (kind: Kind) => {
      if (kind === 'outOfOffice') return (await profile()).out
      return away ?? taut.users.isAway()
    }
    /** Whether the status is still the one that the plugin set, without a request. */
    const looksSet = (kind: Kind, held: Held) => {
      if (kind === 'away') return away !== false
      const me = taut.users.get(taut.me())
      return (
        me?.status === held.status?.text &&
        me?.statusEmoji.replace(/^:|:$/g, '') === held.status?.emoji
      )
    }
    const setStatus = (next: Status & { until: number }, out: boolean) =>
      taut.slack('users.profile.set', {
        profile: {
          status_text: next.text,
          status_emoji: next.emoji && `:${next.emoji}:`,
          status_expiration: Math.round(next.until / 1000),
          status_text_canonical: out ? OUT : '',
          ooo_message: out && reply ? [taut.richText(reply)] : [],
        },
      })
    const setPresence = async (to: 'away' | 'active') => {
      await taut.slack('presence.set', { presence: to })
      away = to === 'away'
    }
    const pausedUntil = async () => {
      const info = await taut.slack('dnd.info', { user: taut.me() })
      return info.snooze_enabled ? Number(info.snooze_endtime) * 1000 : 0
    }

    // ---- changes ----

    /** Ends the pause that came with the status, unless the user changed it since. */
    const endPause = async (held: Held) => {
      if (!held.snoozed) return
      if (Math.abs((await pausedUntil()) - held.until) < SKEW)
        await taut.slack('dnd.endSnooze')
    }

    const apply = async (kind: Kind, until: number, held?: Held) => {
      const since = Date.now()
      if (kind === 'away') {
        if (held) return { ...held, until }
        await setPresence('away')
        return { until, since }
      }
      const pause = config.pauseNotifications
      const previous = held ? held.previous : await profile()
      // Slack ends it with the window, even if Ruck does not run then.
      await setStatus({ ...status, until }, true)
      const paused = await pausedUntil()
      const snoozed = pause && (held?.snoozed || paused < until)
      if (snoozed && Math.abs(paused - until) >= SKEW)
        await taut.slack('dnd.setSnooze', {
          num_minutes: Math.max(1, Math.round((until - since) / MINUTE)),
        })
      else if (!snoozed && held?.snoozed) await endPause(held)
      return { until, since, previous, status, reply, pause, snoozed }
    }

    /** Undoes what is still the plugin's own. */
    const release = async (kind: Kind, held: Held) => {
      if (kind === 'away') {
        if (await isSet(kind)) await setPresence('active')
        return
      }
      const now = await profile()
      if (now.out || (!now.text && !now.emoji)) {
        const { previous } = held
        const keep =
          previous && (!previous.until || previous.until > Date.now())
        await setStatus(
          keep ? previous : { text: '', emoji: '', until: 0 },
          false
        )
      }
      await endPause(held)
    }

    const differs = (kind: Kind, until: number, held?: Held) =>
      held?.until !== until ||
      (kind === 'outOfOffice' &&
        (held.status?.text !== status.text ||
          held.status?.emoji !== status.emoji ||
          held.reply !== reply ||
          held.pause !== config.pauseNotifications))

    const tick = async (kind: Kind) => {
      const me = taut.users.get(taut.me())
      if (!me) return
      const place = `state:${me.id}`
      const now = Date.now()
      const shift = me.tzOffset * 1000
      const end = endOf(windows[kind], now + shift)
      const until = end === null ? null : end - shift
      const state = storage.get<State>(place, { held: {}, handsOff: {} })
      const held = state.held[kind]
      const free = state.handsOff[kind]
      if (free !== undefined && (until === null || now >= free))
        delete state.handsOff[kind]

      if (held && until === null) {
        await release(kind, held)
        delete state.held[kind]
      } else if (
        held &&
        until !== null &&
        now - held.since > SETTLE &&
        !looksSet(kind, held) &&
        !(await isSet(kind))
      ) {
        // Slack may have ended the status a little early.
        if (held.until - now < SKEW) await release(kind, held)
        else await endPause(held)
        delete state.held[kind]
        state.handsOff[kind] = until
      } else if (
        until !== null &&
        state.handsOff[kind] === undefined &&
        differs(kind, until, held) &&
        // What the user set by hand before the window is not the plugin's to undo.
        (held || !(await isSet(kind)))
      ) {
        state.held[kind] = await apply(kind, until, held)
      } else if (state.handsOff[kind] === free) return
      storage.set(place, state)
    }

    let running = false
    const check = async () => {
      if (running) return
      running = true
      try {
        await tick('outOfOffice')
        await tick('away')
      } catch (error) {
        console.warn('Office Hours could not update your status:', error)
      } finally {
        running = false
      }
    }
    setInterval(check, TICK)
    taut.on('ready', check)

    // ---- settings ----

    const save = (key: string, value: unknown) => {
      storage.set(key, value)
      taut.redraw()
      return check()
    }

    const schedule = (kind: Kind, title: string, help: string) => {
      const list = windows[kind]
      const change = (window: Window, next: Partial<Window>) => {
        Object.assign(window, next)
        save(kind, list)
      }
      const time = (window: Window, index: number, side: 'start' | 'end') => {
        const set = ({ text }: { text: string }) => {
          const next = text.trim().padStart(5, '0')
          if (TIME.test(next) && next !== window[side])
            change(window, { [side]: next })
        }
        return (
          <row w={76}>
            <input
              key={`${kind}-${index}-${side}`}
              label={side === 'start' ? 'From' : 'To'}
              value={window[side]}
              placeholder="17:00"
              onSubmit={set}
              onBlur={set}
            />
          </row>
        )
      }
      return (
        <col gap={8} w="full">
          <text weight={700}>{title}</text>
          <text size={13} color="text-secondary" wrap>
            {help}
          </text>
          {list.map((window, index) => (
            <row key={index} gap={8} align="center" w="full" wrap>
              <row gap={4}>
                {DAYS.map((day, at) => {
                  const on = window.days.includes(day)
                  return (
                    <button
                      key={day}
                      small
                      w={28}
                      minW={28}
                      px={0}
                      active={on}
                      label={DAY_NAMES[at]}
                      onPress={() =>
                        change(window, {
                          days: DAYS.filter((it) =>
                            it === day ? !on : window.days.includes(it)
                          ),
                        })
                      }
                    >
                      {DAY_NAMES[at]?.[0]}
                    </button>
                  )
                })}
              </row>
              {time(window, index, 'start')}
              <text color="text-secondary">to</text>
              {time(window, index, 'end')}
              <text size={13} color="text-secondary" w={56}>
                {minutes(window.end) <= minutes(window.start) && 'next day'}
              </text>
              <button
                icon="close"
                look="ghost"
                small
                label="Remove"
                onPress={() => {
                  list.splice(index, 1)
                  save(kind, list)
                }}
              />
            </row>
          ))}
          <row>
            <button
              small
              onPress={() => {
                const days: Day[] = ['mon', 'tue', 'wed', 'thu', 'fri']
                list.push({ days, start: '17:00', end: '09:00' })
                save(kind, list)
              }}
            >
              Add times
            </button>
          </row>
        </col>
      )
    }

    const setEmoji = ({ text }: { text: string }) => {
      const emoji = text.trim().replace(/^:|:$/g, '')
      if (/\s/.test(emoji) || (!emoji && !status.text)) return
      if (emoji === status.emoji) return
      status = { ...status, emoji }
      save('status', status)
    }
    const setText = ({ text }: { text: string }) => {
      const next = text.trim().slice(0, STATUS_MAX)
      if (next === status.text || (!next && !status.emoji)) return
      status = { ...status, text: next }
      save('status', status)
    }

    taut.settings.panel(() => (
      <col gap={20} w="full">
        {schedule(
          'outOfOffice',
          'Out of office',
          'When to set your status to Out of office, in your Slack time zone'
        )}
        <col gap={8} w="full">
          <text weight={700}>Status</text>
          <row gap={8} align="center" w="full">
            {status.emoji && <emoji name={status.emoji} size={20} />}
            <row w={140}>
              <input
                key="emoji"
                value={status.emoji}
                placeholder="no_entry"
                onSubmit={setEmoji}
                onBlur={setEmoji}
              />
            </row>
            <row grow={1} w={0}>
              <input
                key="status"
                value={status.text}
                placeholder="What's your status?"
                onSubmit={setText}
                onBlur={setText}
              />
            </row>
          </row>
        </col>
        <col gap={8} w="full">
          <text weight={700}>Automatic reply</text>
          <text size={13} color="text-secondary" wrap>
            Sent to people who message you while out. {REPLY_MAX} characters at
            most.
          </text>
          <input
            key="reply"
            value={reply}
            lines={3}
            placeholder="I'm out of office right now."
            onBlur={({ text }) => {
              const next = text.trim().slice(0, REPLY_MAX)
              if (next === reply) return
              reply = next
              save('reply', reply)
            }}
          />
        </col>
        {schedule(
          'away',
          'Away',
          'When to appear away, in your Slack time zone'
        )}
      </col>
    ))
  },
})
