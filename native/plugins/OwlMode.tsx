// Lets you reply and react anonymously as the author of your owl confessions

import { definePlugin, type Message, opt, type Place } from 'taut'

/** The owl apps, with the name that the plugin puts before their numbers. */
const APPS: Record<string, string> = { A0C5L27PB9P: '', A0CDBA8FXDL: 'demo' }
const PATIENCE = 10_000
const KEY = /^[0-9a-f]{64}$/

/** A confession's private key, or null where owl knows the user's account by its hash. */
type Saved = { key: string | null }
type Thread = { channel: string; thread: string }
type Shortcuts = {
  app_actions?: {
    app_id: string
    actions?: { type: string; action_id: string; name: string }[]
  }[]
}

const appOf = (id: string) =>
  Object.keys(APPS).find(
    (app) => APPS[app] === (/^[a-z]+(?=-)/.exec(id)?.[0] ?? '')
  )
const isDemo = (id: string) => id.startsWith('demo-')
const labelOf = (id: string) =>
  id.replace(/^(demo-)?/, isDemo(id) ? 'demo #' : '#')
const savedId = (app: string, number: string) =>
  APPS[app] ? `${APPS[app]}-${number}` : number

/** What owl's direct message says about a new confession. */
function confirmation(app: string, text: string) {
  const number = /(?:Post|Confession) #(\d+)/.exec(text)?.[1]
  if (!number) return null
  const id = savedId(app, number)
  const key = /Your private reply key:\s*`*([0-9a-f]{64})/.exec(text)?.[1]
  if (key) return { id, key }
  return text.includes('recognized through its salted hash')
    ? { id, key: null }
    : null
}

export default definePlugin({
  name: 'Owl Mode',
  description:
    'Lets you reply and react anonymously as the author of your owl confessions',
  authors: ['<@U06UYA5GMB5|Jeremy>'],
  category: 'Messages',
  enabledByDefault: true,
  hackClubOnly: true,
  slack: ['client.appCommands', 'apps.actions.v2.execute', 'views.submit'],
  config: {
    autoSave: opt(
      false,
      'Save confession keys in Taut Native whenever owl shows them, without asking'
    ),
  },

  start(taut) {
    const { storage } = taut
    /** Each account on this computer has its own. */
    const place = () => `confessions:${taut.me()}`
    const saved = () => storage.get<Record<string, Saved>>(place(), {})
    const save = (id: string, key: string | null) => {
      storage.set(place(), { ...saved(), [id]: { key } })
      taut.refresh()
    }
    const forget = (id: string) => {
      const { [id]: _, ...rest } = saved()
      storage.set(place(), rest)
      taut.refresh()
    }

    /** Threads where the user turned owl mode on or off in this session. */
    const modes = new Map<string, boolean>()

    /** The confession that a thread is about. */
    const confessionIn = ({ channel, thread }: Partial<Thread>) => {
      if (!channel || !thread) return
      const root = taut.messages.get(channel, thread)
      if (!root?.app || !(root.app in APPS)) return
      const number = /^(\d+): /.exec(root.text)?.[1]
      return number && savedId(root.app, number)
    }
    /** The confession whose author the user is in this thread, while owl mode is on. */
    const speaksIn = (at: Partial<Thread>) => {
      const id = confessionIn(at)
      if (!id || !saved()[id]) return
      return modes.get(`${at.channel}-${at.thread}`) === false ? undefined : id
    }
    const setMode = (at: Partial<Thread>, on: boolean) => {
      modes.set(`${at.channel}-${at.thread}`, on)
      taut.refresh()
    }

    const failed = (title: string, error: unknown) => {
      const text = error instanceof Error ? error.message : String(error)
      taut.modal.open({ title, render: () => <text wrap>{text}</text> })
    }

    // ---- owl's shortcuts ----

    let shortcuts: Promise<Shortcuts> | undefined
    const shortcut = async (app: string, name: string) => {
      shortcuts ??= taut.slack<Shortcuts>('client.appCommands')
      try {
        const found = (await shortcuts).app_actions
          ?.find((it) => it.app_id === app)
          ?.actions?.find(
            (it) => it.type === 'message_action' && it.name.endsWith(name)
          )
        if (found) return found.action_id
      } catch {
        // The next try asks Slack again.
      }
      shortcuts = undefined
      throw new Error(`Owl's "${name}" shortcut isn't available`)
    }

    /** What waits for the dialog that a shortcut opens. Nobody sees that dialog. */
    const dialogs = new Map<string, (view: string) => void>()
    taut.on('view_opened', ({ client_token, view_id }) => {
      dialogs.get(client_token)?.(view_id)
    })

    let last = 0
    const token = () => {
      last = Math.max(Date.now(), last + 1)
      return `web-${last}`
    }

    /** Runs an owl shortcut on a message, and fills in and submits its dialog. */
    const runOwl = async (
      id: string,
      name: string,
      message: { channel: string; ts: string },
      values: Record<string, object>
    ) => {
      const app = appOf(id)
      const own = saved()[id]
      if (!app || !own) throw new Error('This is not your confession')
      const action = await shortcut(app, name)
      const mark = token()
      const opened = new Promise<string>((done, fail) => {
        const timer = setTimeout(() => {
          dialogs.delete(mark)
          fail(new Error("Owl didn't answer"))
        }, PATIENCE)
        dialogs.set(mark, (view) => {
          clearTimeout(timer)
          dialogs.delete(mark)
          done(view)
        })
      })
      const [view] = await Promise.all([
        opened,
        taut.slack('apps.actions.v2.execute', {
          action_id: action,
          app_id: app,
          context: { channel_id: message.channel, message_ts: message.ts },
          client_token: mark,
        }),
      ])
      const key = { type: 'plain_text_input', value: own.key ?? '' }
      const answer = await taut
        .slack('views.submit', {
          client_token: token(),
          view_id: view,
          state: { values: { key: { key }, ...values } },
        })
        .catch((error) => {
          throw /validation/.test(String(error))
            ? new Error("Owl didn't accept your private reply key")
            : error
        })
      const [problem] = Object.values(answer?.errors ?? {})
      if (problem) throw new Error(String(problem))
    }

    const reply = async (id: string, at: Thread, text: string) => {
      try {
        const message = { channel: at.channel, ts: at.thread }
        await runOwl(id, 'Reply anonymously', message, {
          text: {
            text: {
              type: 'rich_text_input',
              rich_text_value: taut.richText(text),
            },
          },
        })
      } catch (error) {
        taut.composer.fill(at, text)
        failed("Owl didn't send your reply", error)
      }
    }

    // ---- everything that would show who the user is ----

    taut.composer.onSend((text, outgoing) => {
      const id = speaksIn(outgoing)
      const { channel, thread } = outgoing
      if (!id || !channel || !thread) return
      if (
        outgoing.files ||
        outgoing.broadcast ||
        outgoing.scheduled ||
        outgoing.command
      ) {
        failed("Owl didn't send your reply", 'Owl can only send text')
        return false
      }
      if (/<[@!]/.test(text) && !storage.get('mentionsWarned', false)) {
        storage.set('mentionsWarned', true)
        taut.modal.open({
          title: 'Owl will show mentions as plain IDs',
          submit: 'Send anyway',
          render: () => <text wrap>People you mention won't be notified.</text>,
          onSubmit: () => {
            reply(id, { channel, thread }, text)
            taut.composer.clear({ channel, thread })
          },
        })
        return false
      }
      reply(id, { channel, thread }, text)
      return true
    })
    taut.composer.onTyping((at) => (speaksIn(at) ? false : undefined))
    taut.composer.onDraft((at) => (speaksIn(at) ? false : undefined))
    taut.messages.onReact((message, name) => {
      const thread = message.thread ?? message.ts
      const id = speaksIn({ channel: message.channel, thread })
      if (!id) return
      // Owl takes the name without a skin tone.
      const emoji = name.split('::')[0]
      const selected = {
        text: { type: 'plain_text', text: `:${emoji}:` },
        value: emoji,
      }
      runOwl(id, 'React anonymously', message, {
        emoji: {
          emoji: { type: 'external_select', selected_option: selected },
        },
      }).catch((error) => failed("Owl didn't react", error))
      return true
    })

    // ---- the message box ----

    const claim = (at: Place, id: string) =>
      taut.modal.open({
        title: `Reply as the author of ${labelOf(id)}`,
        submit: 'Save in Taut Native',
        render: () => {
          const typed = taut.field('key').trim()
          return (
            <col gap={8} w="full">
              <text weight={700}>Private reply key</text>
              <input key="key" secret autofocus onChange={taut.redraw} />
              <text
                size={13}
                color={typed && !KEY.test(typed) ? 'red' : 'text-secondary'}
                wrap
              >
                {typed && !KEY.test(typed)
                  ? 'Owl reply keys are 64 hexadecimal characters'
                  : 'Leave blank if you chose the Slack account hash'}
              </text>
            </col>
          )
        },
        onSubmit: ({ key = '' }) => {
          const typed = key.trim()
          if (typed && !KEY.test(typed)) return false
          save(id, typed || null)
          setMode(at, true)
        },
      })

    const showDetails = (id: string) => {
      const key = saved()[id]?.key
      taut.modal.open({
        title: `Owl ${labelOf(id)}`,
        submit: 'Forget',
        danger: true,
        render: () =>
          key ? (
            <col gap={8} w="full">
              <text weight={700}>Private reply key</text>
              <text mono size={13} selectable wrap>
                {key}
              </text>
              <text size={13} color="text-secondary" wrap>
                Copy it before you forget it here. Owl can't show it again.
              </text>
            </col>
          ) : (
            <text wrap>Saved in Taut Native, linked to your account hash</text>
          ),
        onSubmit: () => forget(id),
      })
    }

    taut.composer.button({
      icon: 'glasses',
      when: confessionIn,
      active: speaksIn,
      label: (at) => {
        if (speaksIn(at)) return 'Reply as yourself'
        return isDemo(confessionIn(at) ?? '')
          ? 'Reply via (demo) Owl'
          : 'Reply anonymously via Owl'
      },
      run: (at) => {
        const id = confessionIn(at)
        if (id && !saved()[id]) claim(at, id)
        else if (id) setMode(at, !speaksIn(at))
      },
    })
    taut.composer.banner((at) => {
      const id = speaksIn(at)
      if (!id) return
      const color = isDemo(id) ? 'red' : 'blue'
      return (
        <row
          w="full"
          gap={8}
          px={12}
          py={6}
          radius={8}
          align="center"
          border={color}
        >
          <icon name="glasses" size={18} color={color} />
          <text size={13}>
            {isDemo(id)
              ? 'Replying via (demo) Owl'
              : 'Replying anonymously via Owl'}
          </text>
          <button
            icon="info"
            look="ghost"
            small
            label="Details"
            onPress={() => showDetails(id)}
          />
        </row>
      )
    })

    // ---- keys in owl's direct messages ----

    const shown = (message: Message) => {
      if (!message.channel.startsWith('D')) return null
      if (!message.app || !(message.app in APPS)) return null
      return confirmation(message.app, taut.messages.body(message))
    }
    taut.messages.footer((message) => {
      const found = shown(message)
      if (!found) return
      const own = !!saved()[found.id]
      return (
        <row gap={8} pt={4}>
          <button
            icon="glasses"
            small
            disabled={own}
            onPress={() => save(found.id, found.key)}
          >
            {own ? 'Saved in Taut Native' : 'Save in Taut Native'}
          </button>
          {own && (
            <button small onPress={() => forget(found.id)}>
              Forget
            </button>
          )}
        </row>
      )
    })
    if (taut.config.autoSave)
      taut.on('message', (message) => {
        const found = shown(message)
        if (found && !saved()[found.id]) save(found.id, found.key)
      })
  },
})
