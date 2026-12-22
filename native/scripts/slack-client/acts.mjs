// What people do, for a record of the requests that Slack's client makes. The test
// `crates/app/src/requests.rs` does the same things in Taut and compares the two.
// Each act is [name, what to do, what to do before the record starts, whether the client starts
// again]. It starts on #general.
const qa = (name) => `[data-qa="${name}"]`
const other = `${qa('message_container')}:has-text("docs sprint")`
const channel = (name) => (page) =>
  page.click(qa(`channel_sidebar_name_${name}`))
const write = async (page, text, field = qa('message_input')) => {
  await page.locator(field).last().click()
  await page.keyboard.type(text, { delay: 15 })
}
const item = (page, text) =>
  page
    .locator('[role="menuitem"], [role="option"], [role="menuitemradio"]')
    .filter({ hasText: text })
    .first()
    .click()
const button = (page, text) =>
  page
    .locator('[role="dialog"], .c-sk-modal')
    .last()
    .locator(`button:has-text("${text}")`)
    .last()
    .click()
const say =
  (text, keys = ['Enter']) =>
  async (page) => {
    await write(page, text)
    for (const key of keys) await page.keyboard.press(key)
  }
const more = (message, text) => async (page) => {
  await page.locator(message).last().hover()
  await page.locator(qa('more_message_actions')).last().click()
  await item(page, text)
}
const organize = (text) => async (page) => {
  await page.locator(other).hover()
  await page.locator(qa('more_message_actions')).last().click()
  await page.locator('[role="menuitem"]:has-text("Organize")').hover()
  await item(page, text)
}
// For the pages whose buttons a fresh workspace hides. This starts the client again.
const go = (view) => async (page) => {
  await page.goto(page.url().replace(/[^/]+$/, view), {
    waitUntil: 'domcontentloaded',
  })
  await page.waitForTimeout(8000)
}
const mine = `${qa('message_container')}:has-text("A line of mine")`
const thread = async (page) => {
  await channel('code')(page)
  await page.click(qa('reply_bar_count'))
}
const settings = (tab) => async (page) => {
  await page.click(qa('channel_name_button'))
  if (tab)
    await page
      .locator('.p-about_modal, .c-sk-modal, [role="dialog"]')
      .getByText(tab, { exact: true })
      .first()
      .click()
}

// The sections of the Files sidebar.
const line = (page, text) => page.getByText(text, { exact: true }).first()
const files = async (page) => {
  await page.click(qa('tab_rail_files_button'))
  await page.waitForTimeout(3500)
}
const star = (text) => async (page) => {
  await page.locator(qa('star-file-button')).first().click()
  await item(page, text)
}
const section = (name, text, then) => async (page) => {
  await line(page, name).click({ button: 'right' })
  await item(page, text)
  await then?.(page)
}

export default [
  ['open-channel', channel('ship')],
  ['open-dm', channel('ada-okafor')],
  ['open-thread', thread],
  ['send', say('A line of mine')],
  [
    'send-rich',
    async (page) => {
      await write(page, 'Hello @ada')
      await page.waitForTimeout(500)
      await page.keyboard.press('Enter')
      await page.keyboard.type(' and ', { delay: 15 })
      await page.keyboard.press('Control+b')
      await page.keyboard.type('bold', { delay: 15 })
      await page.keyboard.press('Control+b')
      await page.keyboard.type(' https://example.com ', { delay: 15 })
      await page.keyboard.press('Enter')
    },
  ],
  [
    'edit',
    async (page) => {
      await more(mine, 'Edit message')(page)
      await page.waitForTimeout(500)
      await page.keyboard.type(' with more')
      await page.keyboard.press('Enter')
    },
  ],
  [
    'react',
    async (page) => {
      await page.locator(other).hover()
      await page.locator(qa('add_reaction')).last().click()
      await page.keyboard.type('rocket', { delay: 30 })
      await page.waitForTimeout(600)
      await page.keyboard.press('Enter')
    },
  ],
  [
    'unreact',
    (page) =>
      page
        .locator(other)
        .locator(`${qa('reactji')}:has([data-stringify-emoji=":rocket:"])`)
        .click(),
  ],
  [
    'delete',
    async (page) => {
      await more(mine, 'Delete message')(page)
      await page.locator(qa('dialog_go')).click()
    },
  ],
  ['pin', organize('Pin to')],
  [
    'unpin',
    async (page) => {
      await organize('Un-pin')(page)
      await page.locator(qa('dialog_go')).click()
    },
  ],
  [
    'save',
    async (page) => {
      await page.locator(other).hover()
      await page
        .locator('[aria-label="Save for later"], [data-qa="later"]')
        .last()
        .click()
    },
  ],
  [
    'unsave',
    async (page) => {
      await page.locator(other).hover()
      await page.locator('[aria-label="Remove from Later"]').last().click()
    },
  ],
  ['mark-unread', more(other, 'Mark unread')],
  ['follow', more(other, 'Get notified about new replies')],
  [
    'unfollow',
    more(other, 'Turn off notifications for replies'),
    async (page) => {
      await more(other, 'Get notified about new replies')(page)
      await page.waitForTimeout(800)
    },
  ],
  [
    'remind',
    async (page) => {
      await page.locator(other).hover()
      await page.locator(qa('more_message_actions')).last().click()
      await page.locator('[role="menuitem"]:has-text("Remind me")').hover()
      await item(page, 'In 1 hour')
    },
  ],
  [
    'reply',
    async (page) => {
      await write(page, 'A reply of mine')
      await page.keyboard.press('Enter')
    },
    thread,
  ],
  [
    'reply-broadcast',
    async (page) => {
      await write(page, 'A reply for all')
      await page.locator('label:has-text("Also send to")').last().click()
      await page.locator(qa('texty_send_button')).last().click()
    },
    thread,
  ],
  [
    'draft',
    async (page) => {
      await write(page, 'Not finished')
      await channel('random')(page)
      await page.waitForTimeout(3000)
    },
  ],
  [
    'schedule',
    async (page) => {
      // The words of the act before are still there.
      await write(page, '')
      await page.keyboard.press('Control+a')
      await page.keyboard.type('Later than now', { delay: 15 })
      await page.click(qa('texty_send_options_button'))
      await page.locator('[role="menuitem"]').nth(1).click()
    },
  ],
  ['command', say('/shrug fine', ['Escape', 'Enter'])],
  ['me-message', say('/me waves', ['Escape', 'Enter'])],
  [
    'upload',
    async (page) => {
      const [chooser] = await Promise.all([
        page.waitForEvent('filechooser'),
        (async () => {
          await page.click(qa('shortcuts_menu_trigger__Channel'))
          await item(page, 'Upload from your computer')
        })(),
      ])
      await chooser.setFiles({
        name: 'notes.txt',
        mimeType: 'text/plain',
        buffer: Buffer.from('some notes'),
      })
      await page.waitForTimeout(1500)
      await write(page, 'With a file')
      await page.keyboard.press('Enter')
      await page.waitForTimeout(2500)
    },
  ],
  [
    'share',
    async (page) => {
      await page.locator(other).hover()
      await page
        .locator('[aria-label="Forward message..."], [data-qa="share_message"]')
        .last()
        .click()
      await page.waitForTimeout(700)
      await page.keyboard.type('random', { delay: 40 })
      await page.waitForTimeout(700)
      await page.keyboard.press('Enter')
      await button(page, 'Share')
    },
  ],
  [
    'search',
    async (page) => {
      await page.click(qa('top_nav_search'))
      await page.keyboard.type('printer', { delay: 40 })
      await page.keyboard.press('Enter')
      await page.waitForTimeout(2000)
    },
  ],
  [
    'search-files',
    async (page) => {
      await page.click(qa('top_nav_search'))
      await page.keyboard.type('printer', { delay: 40 })
      await page.keyboard.press('Enter')
      await page.waitForTimeout(2000)
      await page.locator('[role="tab"]:has-text("Files")').last().click()
    },
  ],
  [
    'switcher',
    async (page) => {
      await page.keyboard.press('Control+k')
      await page.keyboard.type('wre', { delay: 60 })
    },
  ],
  ['activity', (page) => page.click(qa('tab_rail_activity_button'))],
  ['dms', (page) => page.click(qa('tab_rail_dms_button'))],
  ['files', (page) => page.click(qa('tab_rail_files_button'))],
  ['later', go('later'), null, true],
  ['profile', (page) => page.locator(qa('message_sender_name')).last().click()],
  ['channel-details', settings()],
  ['channel-members', settings('Members')],
  ['channel-settings', settings('Settings')],
  [
    'mute',
    async (page) => {
      await page.click(qa('channel_sidebar_name_ship'), { button: 'right' })
      await page
        .locator('[role="menuitem"]:has-text("notification")')
        .first()
        .hover()
      await item(page, 'Mute')
    },
  ],
  [
    'unmute',
    async (page) => {
      await page.click(qa('channel_sidebar_name_ship'), { button: 'right' })
      await page
        .locator('[role="menuitem"]:has-text("notification")')
        .first()
        .hover()
      await item(page, 'Mute')
    },
  ],
  [
    'away',
    async (page) => {
      await page.click(qa('user-button'))
      await item(page, 'Set yourself as')
    },
  ],
  [
    'status',
    async (page) => {
      await page.click(qa('user-button'))
      await page.locator('text=Update your status').first().click()
      await page.waitForTimeout(500)
      await page.keyboard.type('Out at sea')
      await button(page, 'Save')
    },
  ],
  [
    'pause',
    async (page) => {
      await page.click(qa('user-button'))
      await page
        .locator('[role="menuitem"]:has-text("Pause notifications")')
        .hover()
      await item(page, '30 minutes')
    },
  ],
  [
    'create-channel',
    async (page) => {
      await page.click(qa('channel_sidebar_add_more_items_channel'))
      await item(page, 'Create a new channel')
      await page.waitForTimeout(700)
      await page.keyboard.type('new-things')
      await button(page, 'Next')
      await page.waitForTimeout(500)
      await button(page, 'Create')
    },
  ],
  [
    'leave',
    async (page) => {
      await page.click(qa('channel_sidebar_name_ship'), { button: 'right' })
      await item(page, 'Leave channel')
    },
  ],
  [
    'browse',
    async (page) => {
      await page.click(qa('channel_sidebar_add_more_items_channel'))
      await item(page, 'Browse channels')
    },
  ],
  [
    'preference',
    async (page) => {
      await page.click(qa('workspace_actions_button'))
      await item(page, 'Preferences')
      await page.waitForTimeout(800)
      await page.locator('[role="tab"]:has-text("Messages & media")').click()
      await page.locator('label:has-text("Compact")').first().click()
    },
  ],
  ['star-file', star('Starred'), files],
  ['unstar-file', star('Remove from'), files],
  [
    'file-section',
    async (page) => {
      await star('Create section')(page)
      await page.waitForTimeout(500)
      await page.keyboard.type('Papers')
      await button(page, 'Save')
    },
    files,
  ],
  [
    'rename-file-section',
    section('Papers', 'Rename', async (page) => {
      await page.waitForTimeout(500)
      await page.keyboard.press('Control+a')
      await page.keyboard.type('Drawings')
      await button(page, 'Save')
    }),
    files,
  ],
  [
    'sort-file-section',
    async (page) => {
      await line(page, 'Drawings').click({ button: 'right' })
      await page.locator('[role="menuitem"]:has-text("Sort")').hover()
      await item(page, 'A-Z')
    },
    files,
  ],
  [
    'close-file-section',
    (page) => line(page, 'Drawings').click(),
    files,
  ],
  [
    'delete-file-section',
    section('Drawings', 'Delete', (page) => button(page, 'Confirm')),
    files,
  ],
  [
    'org-chart',
    (page) => page.getByText('Org Chart').first().click(),
    async (page) => {
      await page.keyboard.press('Control+Shift+E')
      await page.waitForTimeout(1500)
    },
  ],
]
