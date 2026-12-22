// Lets you jump through long threads to the top, bottom or a date, or 100 replies at a time

import { definePlugin, opt } from 'taut'

const MIN_REPLIES = 50

export default definePlugin({
  name: 'Thread Jump',
  description:
    'Lets you jump through long threads to the top, bottom or a date, or 100 replies at a time',
  authors: ['<@U06UYA5GMB5|Jeremy>'],
  category: 'Messages',
  enabledByDefault: true,
  slack: ['conversations.replies'],
  config: {
    step: opt.number(100, 'Replies to move each step', { min: 1, max: 1000 }),
  },

  start(taut) {
    const step = Math.min(1000, Math.max(1, Math.round(taut.config.step)))
    /** Where the last jump went, by thread. A thread opens at its end. */
    const places = new Map<string, string>()
    let problem = ''

    const open = (channel: string, root: string, last: string) => {
      const key = `${channel}/${root}`
      const go = (ts: string) => {
        problem = ''
        places.set(key, ts)
        taut.open.thread(channel, root, ts)
        taut.redraw()
      }
      const replies = async (params: Record<string, unknown>) => {
        const { messages = [] } = await taut.slack<{
          messages?: { ts: string }[]
        }>('conversations.replies', { channel, ts: root, ...params })
        return messages.map(({ ts }) => ts).filter((ts) => ts !== root)
      }
      const find = async (search: () => Promise<string>) => {
        try {
          go(await search())
        } catch {
          problem = 'Slack did not answer. Try again.'
          taut.redraw()
        }
      }
      const at = () => places.get(key) ?? last

      const back = () =>
        find(async () => {
          if (at() === root) return root
          const before = await replies({ latest: at(), limit: step })
          return before.at(-step) ?? root
        })
      const ahead = () =>
        find(async () => {
          const after = await replies({ oldest: at(), limit: step })
          return after[step - 1] ?? last
        })
      const toDate = (text: string) => {
        const [, year, month, day] =
          /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(text.trim()) ?? []
        if (!year) {
          problem = 'Write the date as 2026-01-31.'
          return taut.redraw()
        }
        return find(async () => {
          const start = new Date(+year, Number(month) - 1, Number(day))
          const oldest = start.getTime() / 1000
          const [first] = await replies({ oldest, limit: 1 })
          return first ?? last
        })
      }

      taut.modal.open({
        title: 'Jump in thread',
        render: () => (
          <col gap={8} w="full">
            <row gap={8}>
              <button onPress={() => go(root)}>Top</button>
              <button label={`${step} replies back`} onPress={back}>
                -{step}
              </button>
              <button label={`${step} replies ahead`} onPress={ahead}>
                +{step}
              </button>
              <button onPress={() => go(last)}>Bottom</button>
            </row>
            <row gap={8} w="full">
              <row grow={1}>
                <input
                  key="date"
                  label="Date"
                  placeholder="Date, such as 2026-01-31"
                  onSubmit={({ text }) => toDate(text)}
                />
              </row>
              <button onPress={() => toDate(taut.field('date'))}>
                Jump to date
              </button>
            </row>
            {problem !== '' && <text color="red">{problem}</text>}
          </col>
        ),
      })
    }

    taut.threads.header(({ channel, thread }) => {
      const root = taut.messages.get(channel ?? '', thread ?? '')
      if (!channel || !root?.lastReply || root.replies < MIN_REPLIES) return
      const last = root.lastReply
      return (
        <button
          small
          icon="up-down"
          label="Jump in thread"
          onPress={() => open(channel, root.ts, last)}
        />
      )
    })
  },
})
