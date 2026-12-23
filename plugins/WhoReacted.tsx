// Shows the avatars of everyone who reacted, next to each reaction

import { definePlugin, opt } from 'taut'

export default definePlugin({
  name: 'Who Reacted',
  description:
    'Shows the avatars of everyone who reacted, next to each reaction',
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'Messages',
  config: {
    maxAvatars: opt.number(
      4,
      'How many avatars to show before the rest collapse into a +N',
      { min: 1, max: 20 }
    ),
  },

  start(taut) {
    const { maxAvatars } = taut.config

    taut.messages.reactions(({ users }) => {
      if (!users.length) return
      const rest = users.length - maxAvatars
      return (
        <row align="center" ml={4}>
          {users.slice(0, maxAvatars).map((user, at) => (
            <row
              key={user}
              ml={at && -5}
              radius={8}
              border="raised"
              borderWidth={1}
            >
              <avatar user={user} size={14} round />
            </row>
          ))}
          {rest > 0 && (
            <text size={11} weight={700} ml={3}>
              +{rest}
            </text>
          )}
        </row>
      )
    })
  },
})
