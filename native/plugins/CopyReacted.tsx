// Copies the list of people who reacted to a message

import { definePlugin, type Message, opt, type Reaction } from 'taut'

const SEPARATORS = { space: ' ', newline: '\n', comma: ', ' }

const isPartial = ({ count, users }: Reaction) => count > users.length

export default definePlugin({
  name: 'Copy Reacted',
  description: 'Copies the list of people who reacted to a message',
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'Messages',
  slack: ['users.info', 'reactions.get'],
  config: {
    format: opt.choice('mentions', 'How each person is written', [
      { value: 'mentions', label: 'Mentions (<@U123>)' },
      { value: 'names', label: 'Display names' },
      { value: 'handles', label: 'Handles (@username)' },
    ]),
    separator: opt.choice('space', 'What goes between people', [
      { value: 'space', label: 'Spaces' },
      { value: 'newline', label: 'New lines' },
      { value: 'comma', label: 'Commas' },
    ]),
  },

  start(taut) {
    const write = async (id: string) => {
      if (taut.config.format === 'mentions') return `<@${id}>`
      let user = taut.users.get(id)
      if (!user) {
        const info = await taut.slack('users.info', { user: id })
        const { display_name, real_name } = info.user.profile ?? {}
        user = {
          name: display_name || real_name || id,
          handle: info.user.name,
        } as NonNullable<typeof user>
      }
      return taut.config.format === 'names' ? user.name : `@${user.handle}`
    }

    const copy = async (message: Message, reactions: Reaction[]) => {
      try {
        // Slack leaves people out of popular reactions.
        if (reactions.some(isPartial)) {
          const names = new Set(reactions.map((reaction) => reaction.name))
          // An organization can refuse this. The list is then short, and the toast says so.
          const full = await taut
            .slack<{ message: { reactions: Reaction[] } }>('reactions.get', {
              channel: message.channel,
              timestamp: message.ts,
              full: true,
            })
            .catch(() => null)
          if (full)
            reactions = full.message.reactions.filter((it) =>
              names.has(it.name)
            )
        }
        const people = [...new Set(reactions.flatMap((it) => it.users))]
        const lines = await Promise.all(people.map(write))
        taut.copy(lines.join(SEPARATORS[taut.config.separator]))
        const copied = `Copied ${lines.length} ${lines.length === 1 ? 'person' : 'people'}`
        taut.toast(
          reactions.some(isPartial)
            ? `${copied}. Slack did not name everyone who reacted.`
            : copied
        )
      } catch {
        taut.toast('Could not load everyone who reacted')
      }
    }

    taut.messages.action({
      label: 'Copy who reacted',
      icon: 'copy',
      when: ({ reactions }) => reactions.length,
      run(message) {
        const { reactions } = message
        if (reactions.length === 1) return copy(message, reactions)
        const known = new Set(reactions.flatMap((it) => it.users)).size
        const most = Math.max(known, ...reactions.map((it) => it.count))
        const pick = (chosen: Reaction[]) => {
          taut.modal.close()
          return copy(message, chosen)
        }
        taut.modal.open({
          title: 'Copy who reacted',
          render: () => (
            <row gap={8} wrap w="full">
              <button onPress={() => pick(reactions)}>
                Everyone ({reactions.some(isPartial) ? `${most}+` : known})
              </button>
              {reactions.map((reaction) => (
                <button
                  key={reaction.name}
                  label={`:${reaction.name}:`}
                  onPress={() => pick([reaction])}
                >
                  <emoji name={reaction.name} />
                  <text weight={700}>{reaction.count}</text>
                </button>
              ))}
            </row>
          ),
        })
      },
    })
  },
})
