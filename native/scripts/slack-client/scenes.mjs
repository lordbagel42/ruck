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
const listTab = async (page) => {
  await channel('ship')(page)
  await page.click('[role="tab"]:has-text("Launch plan")')
}
const listView = (name) => async (page) => {
  await listTab(page)
  await page.click('button:has-text("All items")')
  await page
    .locator('.p-list_view_menu, .c-popover, .ReactModal__Content')
    .getByText(name, { exact: true })
    .click()
}
const listRow = '[data-qa="grid-field"]:has-text("Load test with")'
const listCell =
  (name, times = 1) =>
  async (page) => {
    await listTab(page)
    await page
      .locator(`[data-qa="grid-field"]:has-text("${name}")`)
      .first()
      .click({ clickCount: times })
  }
const mock = (action, body) =>
  fetch(`${process.env.MOCK ?? 'http://127.0.0.1:4040'}/mock/${action}`, {
    method: 'POST',
    body: JSON.stringify(body),
  })
const guest = (user, more) =>
  mock('huddle', { channel: 'general', action: 'join', user, ...more })
// Starts a huddle with two others in it. Slack opens a window for it, which becomes a frame over
// the page here, because Playwright cannot load the styles of such a window.
const huddle = (size, then) => async (page) => {
  await mock('huddle', { channel: 'general', action: 'end' })
  await page.evaluate((size) => {
    window.open = () => {
      const frame = document.createElement('iframe')
      const [width, height] = size ?? [0, 0]
      frame.id = 'huddle'
      frame.style.cssText = `position:fixed;left:0;top:0;width:${width}px;height:${height}px;border:0;z-index:99999`
      document.body.append(frame)
      return frame.contentWindow
    }
  }, size)
  await page.click(`${qa('huddle_channel_header_button')} button`)
  await page.waitForTimeout(2500)
  await guest('UADA', { tone: 300 })
  await guest('UWREN', { silent: true, muted: true })
  await page.waitForTimeout(2500)
  await then?.(page.frameLocator('#huddle'), page)
}
const inHuddle = (name) =>
  huddle([1100, 760], (frame) =>
    frame
      .locator(`[aria-label="${name}"], ${qa(name)}`)
      .last()
      .click()
  )
const directory = (tab) => async (page) => {
  await click('channel_sidebar_add_more_items_channel')(page)
  await page.click('text=Browse channels')
  if (tab) await page.click(`[role="tab"]:has-text("${tab}")`)
}
export default {
  huddle: huddle(),
  'huddle-window': huddle([565, 356]),
  'huddle-large': huddle([1100, 760]),
  // A guest with a camera and a shared screen.
  'huddle-share': huddle([1100, 760], async (_, page) => {
    for (const action of ['camera', 'share'])
      await mock('huddle', { action, user: 'UADA', on: true })
    await page.waitForTimeout(4000)
  }),
  'huddle-mic': inHuddle('Audio settings'),
  'huddle-camera': inHuddle('Video settings'),
  'huddle-stickers': inHuddle('Choose sticker'),
  'huddle-reactions': inHuddle('Add reaction'),
  'huddle-more': inHuddle('huddle_toolbar_menu_button'),
  'huddle-network': inHuddle('Open troubleshooting panel'),
  'huddle-people': inHuddle('View members'),
  // What the others see of a sticker and a reaction, and the name under the pointer.
  'huddle-marks': huddle([1100, 760], async (frame, page) => {
    await frame.locator('[aria-label="Raise hand"]').click()
    await frame.locator('[aria-label="Add reaction"]').click()
    await page.waitForTimeout(800)
    await frame.locator('[data-name="tada"]').first().click()
    await frame.locator(qa('huddle_peer_tile_userId_UWREN')).hover()
    await page.waitForTimeout(400)
  }),
  // Somebody asks the user to come in.
  'huddle-invite': async (page) => {
    await mock('huddle', { channel: 'general', action: 'end' })
    await page.waitForTimeout(1500)
    await guest('UADA', { tone: 300 })
    await page.waitForTimeout(1500)
    await mock('huddle', { channel: 'general', action: 'invite', user: 'UADA' })
    await page.waitForTimeout(2500)
  },
  list: listTab,
  'list-board': listView('Board'),
  'list-groups': listView('By status'),
  'list-views': async (page) => {
    await listTab(page)
    await page.click('button:has-text("All items")')
  },
  'list-select': async (page) => {
    await listCell('In progress')(page)
    await page.keyboard.press('Enter')
  },
  'list-people': async (page) => {
    await listCell('In progress')(page)
    await page.keyboard.press('ArrowRight')
    await page.keyboard.press('Enter')
  },
  'list-text': listCell('Order stickers', 2),
  'list-date': listCell('12/27/2026', 2),
  'list-item': async (page) => {
    await listTab(page)
    await page.hover(listRow)
    await page
      .locator(listRow)
      .locator('[data-qa="open_record_button"]')
      .click()
  },
  'list-row-menu': async (page) => {
    await listTab(page)
    await page.hover(listRow)
    await page
      .locator('.p-row_container:has-text("Load test with") button')
      .first()
      .click()
  },
  'list-column-menu': async (page) => {
    await listTab(page)
    await page.locator('[data-qa="select"]').first().click()
  },
  'list-filters': async (page) => {
    await listTab(page)
    await page.click('button:has([data-qa="filters"])')
  },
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
  'browse-channels': directory(),
  external: directory('External'),
  invitations: directory('Invitations'),
  'user-menu': click('user-button'),
  profile: click('message_sender_name'),
  'profile-card': (page) => page.hover(qa('message_sender_name')),
  dms: click('tab_rail_dms_button'),
  activity: click('tab_rail_activity_button'),
  // Only with the experiment `silent_sidebar`.
  'focus-mode': click('silent-sidebar-trigger'),
  files: click('tab_rail_files_button'),
  more: click('tab_rail_browse_button'),
  create: (page) => page.click('[aria-label="Create new"]'),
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
  workflows: async (page) => {
    await channel('ship')(page)
    await page.click('[role="tab"]:has-text("Workflows")')
  },
  tools: async (page) => {
    await click('tab_rail_browse_button')(page)
    await page.click('text=Create and find workflows')
    await page.getByText('Workflows', { exact: true }).first().click()
  },
  apps: async (page) => {
    await click('tab_rail_browse_button')(page)
    await page.click('text=Create and find workflows')
  },
  'workflow-form': async (page) => {
    await channel('help')(page)
    await page.click('button:has-text("Report a bug")')
  },
  'add-workflow': async (page) => {
    await channel('ship')(page)
    await click('add-channel-tab-icon')(page)
    await page.click('[role="menuitem"]:has-text("Workflow")')
  },
  'sidebar-settings': click('sweeper_button'),
}
