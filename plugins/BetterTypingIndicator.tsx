// Shows as many typing people as possible and lets you view their profiles

import { definePlugin } from 'taut'

/** Points that one letter takes at this size, a little more than the average. */
const LETTER = 6.6
/** The sidebar, the edges of the page, and "are typing". */
const AROUND = 420
const THREAD = 400

export default definePlugin({
  name: 'Better Typing Indicator',
  description:
    'Shows as many typing people as possible and lets you view their profiles',
  authors: ['<@U06UYA5GMB5|Jeremy>'],
  category: 'Message Box',
  enabledByDefault: true,

  start(taut) {
    taut.typing.view((people) => {
      if (!people.length) return
      const inThread = !!taut.channels.current().thread
      let room = taut.window.size().width - AROUND - (inThread ? THREAD : 0)
      let named = 0
      for (const { name } of people) {
        room -= (Math.min(name.length, 20) + 2) * LETTER
        if (named && room < 0) break
        named++
      }
      const others = people.slice(named)
      const parts = people.slice(0, named).map(({ id, name }) => (
        <text
          key={id}
          size={12}
          weight={700}
          color="text-secondary"
          shrink
          truncate
          cursor="pointer"
          onPress={() => taut.open.profile(id)}
        >
          {name}
        </text>
      ))
      if (others.length) {
        parts.push(
          <text
            key="others"
            size={12}
            weight={700}
            color="text-secondary"
            help={others.map(({ name }) => name).join(', ')}
          >
            {others.length} {others.length === 1 ? 'other' : 'others'}
          </text>
        )
      }
      const plain = (key: string, words: string) => (
        <text key={key} size={12} color="text-secondary">
          {words}
        </text>
      )
      return (
        <row align="center" shrink>
          {parts.flatMap((part, at) => [
            at > 0 &&
              plain(`before-${at}`, at === parts.length - 1 ? ' and ' : ', '),
            part,
          ])}
          {plain('end', parts.length > 1 ? ' are typing' : ' is typing')}
        </row>
      )
    })
  },
})
