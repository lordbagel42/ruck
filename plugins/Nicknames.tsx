// Renames members across Slack

import { definePlugin } from 'taut'

export default definePlugin({
  name: 'Nicknames',
  description: 'Renames members across Slack',
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U09KKMHLS15|Izie>'],
  category: 'People',
  enabledByDefault: true,

  start(taut) {
    const nicknames = taut.storage.get<Record<string, string>>('nicknames', {})
    const realName = (id: string) => taut.users.get(id)?.name ?? id

    const save = (id: string, text: string) => {
      const nickname = text.trim()
      if (nickname === (nicknames[id] ?? '')) return
      if (nickname) nicknames[id] = nickname
      else delete nicknames[id]
      taut.storage.set('nicknames', nicknames)
      taut.refresh()
    }

    taut.members.name((user) => nicknames[user.id])

    taut.members.menu({
      label: (user) =>
        nicknames[user.id] ? 'Edit nickname…' : 'Set nickname…',
      run: (user) =>
        taut.modal.open({
          title: `Set nickname for ${user.name}`,
          submit: 'Save',
          render: () => (
            <col gap={8} w="full">
              <text weight={700}>Nickname</text>
              <input
                key="nickname"
                value={nicknames[user.id]}
                placeholder={user.name}
                autofocus
              />
              <text size={13} color="text-secondary">
                Leave blank to show their real name again
              </text>
            </col>
          ),
          onSubmit: (fields) => save(user.id, fields.nickname ?? ''),
        }),
    })

    taut.settings.panel(() => {
      const ids = Object.keys(nicknames).sort((a, b) =>
        realName(a).localeCompare(realName(b))
      )
      if (!ids.length) {
        return (
          <text color="text-secondary" wrap>
            No nicknames yet. Right-click a person's name and choose “Set
            nickname”.
          </text>
        )
      }
      return (
        <col gap={8} w="full">
          {ids.map((id) => (
            <row key={id} gap={12} align="center" w="full">
              <avatar user={id} size={36} />
              <col grow={1} w={0}>
                <text weight={700} truncate>
                  {realName(id)}
                </text>
                <text size={13} color="text-secondary" truncate>
                  @{taut.users.get(id)?.handle ?? '…'}
                </text>
              </col>
              <row grow={1} w={0}>
                <input
                  key={id}
                  value={nicknames[id]}
                  placeholder={realName(id)}
                  onSubmit={({ text }) => save(id, text)}
                  onBlur={({ text }) => save(id, text)}
                />
              </row>
              <button
                icon="close"
                label={`Remove nickname for ${realName(id)}`}
                onPress={() => save(id, '')}
              />
            </row>
          ))}
        </col>
      )
    })
  },
})
