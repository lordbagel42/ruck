// What to do in Slack's client to reach each view. Each scene starts on #general.
const qa = (name) => `[data-qa="${name}"]`
const click = (name) => (page) => page.click(qa(name))
const message = '[data-qa="message_container"]:has-text("docs sprint")'
const type = (text) => async (page) => {
  await page.click(qa('message_input'))
  await page.keyboard.type(text, { delay: 60 })
}
const menu = (item) => async (page) => {
  await page.click(qa('workspace_actions_button'))
  await page.click(`[role="menuitem"]:has-text("${item}")`)
}
const channel = (name) => click(`channel_sidebar_name_${name}`)
export default {
  main: () => {},
  hover: (page) => page.hover(message),
  'message-menu': async (page) => {
    await page.hover(message)
    await page.click(qa('more_message_actions'))
  },
  'react-picker': async (page) => {
    await page.hover(message)
    await page.click(qa('add_reaction'))
  },
  'reaction-tooltip': (page) => page.hover(`${message} ${qa('reactji')}`),
  thread: async (page) => {
    await channel('code')(page)
    await page.click(qa('reply_bar_count'))
  },
  code: channel('code'),
  design: channel('design'),
  'infra-alerts': channel('infra-alerts'),
  dm: channel('ada-okafor'),
  'emoji-picker': click('emoji_toolbar_button'),
  formatting: click('texty_composer_button'),
  mentions: type('hello @a'),
  'emoji-complete': type('hello :par'),
  'channel-complete': type('see #ge'),
  slash: type('/'),
  'composer-text': type('hello there *bold* and `code`'),
  'composer-plus': click('shortcuts_menu_trigger__Channel'),
  schedule: async (page) => {
    await type('hello')(page)
    await page.click(qa('texty_send_options_button'))
  },
  search: click('top_nav_search'),
  'search-results': async (page) => {
    await page.click(qa('top_nav_search'))
    await page.keyboard.type('printer', { delay: 40 })
    await page.keyboard.press('Enter')
  },
  'workspace-menu': click('workspace_actions_button'),
  preferences: menu('Preferences'),
  'channel-details': click('channel_name_button'),
  members: click('avatar_stack'),
  'channel-menu': (page) =>
    page.click(qa('channel_sidebar_name_ship'), { button: 'right' }),
  'section-menu': (page) =>
    page.click(qa('channel_sidebar__section_heading_label__S2'), {
      button: 'right',
    }),
  'browse-channels': click('channel_sidebar_add_more_items_channel'),
  'user-menu': click('user-button'),
  profile: click('message_sender_name'),
  'profile-card': (page) => page.hover(qa('message_sender_name')),
  dms: click('tab_rail_dms_button'),
  activity: click('tab_rail_activity_button'),
  files: click('tab_rail_files_button'),
  more: click('tab_rail_browse_button'),
  compose: click('composer_button'),
  history: click('history_menu_button'),
  'huddle-menu': (page) =>
    page
      .locator(`${qa('huddle_channel_header_button')} button`)
      .last()
      .click(),
  notifications: (page) =>
    page.click(`${qa('view_header')} ${qa('control_button')}`),
  'add-tab': click('add-channel-tab-icon'),
  'sidebar-settings': click('sweeper_button'),
}
