// Blurs private information while others may be able to see your screen

import { definePlugin, opt } from 'taut'

export default definePlugin({
  name: 'Streamer Mode',
  description:
    'Blurs private information while others may be able to see your screen',
  authors: [
    '<@U06UYA5GMB5|Jeremy>',
    '<@U080A3QP42C|Rowan>',
    '<@U07VC9705D4|Miggy>',
  ],
  category: 'Privacy',
  config: {
    blur: opt.number(
      4,
      "In pixels: 4 shows the shape but isn't easily readable",
      { min: 1, max: 10 }
    ),
    shortcut: opt(
      'mod+shift+p',
      'Leave empty for none. "mod" is Ctrl (Cmd on Mac), and a modifier is required'
    ),
    dmPreviewBlur: opt.choice(
      'all',
      'What to blur in DM previews',
      [
        { value: 'all', label: 'Who it is with, and what it says' },
        { value: 'content', label: 'Only what it says' },
      ],
      { label: 'DM preview blur' }
    ),
    privateChannelNames: opt(true, 'Blur the names of private channels'),
    channelListReveal: opt.choice(
      'list',
      'What hovering over a blurred channel in the sidebar unblurs',
      [
        { value: 'list', label: 'The whole list' },
        { value: 'section', label: 'Its section' },
        { value: 'channel', label: 'Only that channel' },
      ]
    ),
    hideVip: opt(true, 'Hide VIP badges and icons', { label: 'Hide VIP' }),
    silenceNotifications: opt(true, "Disable notifications while it's on"),
    alwaysOn: opt(false, 'Keep it on, with no button or shortcut'),
  },

  start(taut) {
    const { config } = taut
    let on = config.alwaysOn || taut.storage.get('on', false)

    const apply = () => {
      taut.set('sidebar.reveal', config.channelListReveal)
      taut.set('vip.hidden', on && config.hideVip)
      taut.refresh()
    }
    const toggle = () => {
      on = !on
      taut.storage.set('on', on)
      apply()
    }
    apply()

    taut.channels.blur(({ kind }) => {
      if (!on || kind === 'public') return
      const names =
        kind === 'private'
          ? config.privateChannelNames
          : kind === 'group' && config.dmPreviewBlur === 'all'
      return { name: names ? config.blur : 0, text: config.blur }
    })
    taut.notifications.allow(() => !(on && config.silenceNotifications))

    if (config.alwaysOn) return
    taut.window.button({
      label: () => (on ? 'Turn off streamer mode' : 'Turn on streamer mode'),
      icon: () => (on ? 'eye-off' : 'eye'),
      active: () => on,
      run: toggle,
    })
    if (/(mod|cmd|ctrl|alt|option)\s*\+/i.test(config.shortcut))
      taut.window.shortcut(config.shortcut, toggle)
  },
})
