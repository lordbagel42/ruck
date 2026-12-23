// Shows admins the "Only certain people can post" box where only admins can post

import { type Channel, definePlugin, type Limit } from 'taut'

export default definePlugin({
  name: 'Restricted Channel Warning',
  description:
    'Shows admins the "Only certain people can post" box where only admins can post',
  authors: ['<@U09KKMHLS15|Izie>', '<@U06UYA5GMB5|Jeremy>'],
  category: 'Message Box',
  enabledByDefault: true,

  start(taut) {
    /** A channel's ID to its rules when the user ignored them, so that new rules show again. */
    const ignored = taut.storage.get<Record<string, string>>('ignored', {})
    const rulesOf = ({ posting, replying }: Channel) =>
      JSON.stringify([posting, replying])

    /** The user can write here only because they are an admin. */
    const adminOnly = (limit?: Limit) =>
      ['admin', 'org_admin'].includes(limit?.roles[0] ?? '') &&
      !limit?.users.includes(taut.me())

    taut.composer.replace(({ channel, thread }) => {
      const it = taut.channels.get(channel ?? '')
      if (!it || it.isReadOnly || ignored[it.id] === rulesOf(it)) return
      const post = !adminOnly(it.posting)
      const reply = !adminOnly(it.replying)
      if (thread ? reply : post) return
      return (
        <row
          w="full"
          px={16}
          py={12}
          gap={8}
          radius={8}
          fill="raised"
          center
          wrap
        >
          <text color="text-secondary" wrap shrink>
            {reply
              ? 'Only certain people can post in this channel, but you can reply in threads'
              : 'Only certain people can post in this channel'}
          </text>
          <button
            small
            onPress={() => {
              ignored[it.id] = rulesOf(it)
              taut.storage.set('ignored', ignored)
              taut.redraw()
            }}
          >
            Post anyway
          </button>
        </row>
      )
    })
  },
})
