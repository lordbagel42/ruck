// Shows Slackbot's custom responses as sent by Slackbot again

import { definePlugin } from 'taut'

export default definePlugin({
  name: 'Bring Back Slackbot',
  description: "Shows Slackbot's custom responses as sent by Slackbot again",
  authors: ['<@U06UYA5GMB5|Jeremy>'],
  category: 'Messages',
  enabledByDefault: true,
  hackClubOnly: true,

  start(taut) {
    taut.messages.decorate(({ user, subtype }) =>
      user === 'USLACKBOT' && subtype === 'slackbot_response'
        ? { user, note: 'Custom response' }
        : null
    )
  },
})
