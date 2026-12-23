// Holds Spotify, SoundCloud and other music embeds until you click to load them

import { definePlugin, opt } from 'taut'

const PROVIDERS = [
  { key: 'spotify', label: 'Spotify', domain: 'spotify.com' },
  { key: 'soundcloud', label: 'SoundCloud', domain: 'soundcloud.com' },
  { key: 'appleMusic', label: 'Apple Music', domain: 'music.apple.com' },
] as const

function providerOf(url: string) {
  const host = /^https?:\/\/([^/:?#]+)/i.exec(url)?.[1]?.toLowerCase() ?? ''
  const known = PROVIDERS.find(
    ({ domain }) => host === domain || host.endsWith(`.${domain}`)
  )
  return known ?? { key: 'other', label: host.replace(/^www\./, '') }
}

export default definePlugin({
  name: 'Click to Load',
  description:
    'Holds Spotify, SoundCloud and other music embeds until you click to load them',
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'Privacy',
  config: {
    spotify: opt(true, 'Hold Spotify embeds until clicked'),
    soundcloud: opt(true, 'Hold SoundCloud embeds until clicked', {
      label: 'SoundCloud',
    }),
    appleMusic: opt(true, 'Hold Apple Music embeds until clicked', {
      label: 'Apple Music',
    }),
    other: opt(true, 'Hold embeds from any other site until clicked'),
  },

  start(taut) {
    taut.messages.decorate(({ players }) => {
      const held = players
        ?.map(providerOf)
        .find(({ key }) => taut.config[key as keyof typeof taut.config])
      return held && { holdPreviews: `Load ${held.label}` }
    })
  },
})
