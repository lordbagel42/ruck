// The `taut` module that every plugin imports. The host evaluates this file once in each plugin's
// VM and passes its native functions in. Types and docs for authors: native/plugins/taut.d.ts
return {
  create(native, ui) {
    const hook = (name) => (fn) => {
      if (typeof fn !== 'function') throw new TypeError(`${name} needs a function`)
      native.hook(name, fn)
    }
    // Rune gives a function that draws its own `view` first.
    const draw = (name) => (fn) => {
      if (typeof fn !== 'function') throw new TypeError(`${name} needs a function`)
      native.hook(name, (_, ...args) => {
        const drawn = fn(...args)
        if (typeof drawn === 'string' && drawn) return ui.text({}, drawn)
        return drawn || null
      })
    }
    const item = (place) => (spec) => {
      if (typeof spec?.run !== 'function') throw new TypeError(`${place} needs run()`)
      native.item(place, spec)
    }
    const act = (name) => (...args) => native.act(name, args)

    const option = (type) => (value, help, more) => ({
      ...more,
      option: type,
      value,
      help: help ?? '',
    })
    const opt = Object.assign(option('auto'), {
      number: option('number'),
      text: option('text'),
      color: option('color'),
      secret: (help, more) => option('secret')('', help, more),
      list: option('list'),
      choice: (value, help, choices, more) => ({ ...option('choice')(value, help, more), choices }),
    })

    let saved = null
    const load = () => (saved ??= native.load() ?? {})
    const storage = {
      get: (key, fallback) => load()[key] ?? fallback,
      set(key, value) {
        if (value === undefined) delete load()[key]
        else load()[key] = value
        native.save(load())
      },
    }

    // Answers that a plugin looked up, kept between sessions. Writes are saved in batches.
    const cache = (name, { ttl, max = 2000 }) => {
      const place = `cache.${name}`
      const entries = new Map(storage.get(place, []))
      let timer = null
      return {
        get(key) {
          const entry = entries.get(key)
          return entry && Date.now() - entry[1] < ttl ? entry[0] : undefined
        },
        set(key, value) {
          entries.delete(key)
          entries.set(key, [value, Date.now()])
          if (entries.size > max) entries.delete(entries.keys().next().value)
          timer ??= setTimeout(() => {
            timer = null
            storage.set(place, [...entries])
          }, 2000)
        },
      }
    }

    let modals = 0

    const params = (input) => {
      const out = {}
      for (const [key, value] of Object.entries(input ?? {})) {
        if (value === undefined || value === null) continue
        out[key] = typeof value === 'object' ? JSON.stringify(value) : String(value)
      }
      return out
    }

    const taut = {
      config: {},
      storage,
      cache,
      refresh: act('refresh'),
      redraw: act('redraw'),
      set: (name, value) => native.set(name, value),

      me: () => native.get('me'),
      team: () => native.get('team'),
      users: {
        get: (id) => native.get('user', id),
        all: () => native.get('users'),
        isActive: (id) => native.get('active', id),
        isAway: () => native.get('away'),
      },
      channels: {
        get: (id) => native.get('channel', id),
        all: () => native.get('channels'),
        current: () => native.get('place'),
        name: hook('channel.name'),
        missing: hook('channel.missing'),
        blur: hook('channel.blur'),
        badge: hook('channel.badge'),
        header: draw('channel.header'),
        count: hook('channel.count'),
        find: hook('channel.find'),
        menu: item('channel.menu'),
      },
      members: {
        name: hook('member.name'),
        badge: hook('member.badge'),
        menu: item('member.menu'),
        profile: draw('member.profile'),
      },
      messages: {
        get: (channel, ts) => native.get('message', channel, ts),
        body: ({ channel, ts }) => native.get('body', channel, ts) ?? '',
        decorate: hook('message.decorate'),
        footer: draw('message.footer'),
        text: hook('message.text'),
        replace: (rules) => native.set('text.rules', rules),
        action: item('message.action'),
        reactions: draw('reaction.extra'),
        reactionButton: item('reaction.button'),
        onReact: hook('reaction.add'),
      },
      composer: {
        button: item('composer.button'),
        banner: draw('composer.banner'),
        replace: draw('composer.replace'),
        onSend: hook('composer.send'),
        onDraft: hook('composer.draft'),
        onTyping: hook('composer.typing'),
        onUpload: hook('composer.upload'),
        insert: act('insert'),
        fill: ({ channel, thread }, text) => native.act('fill', [channel, thread, text]),
        clear: ({ channel, thread }) => native.act('fill', [channel, thread]),
      },
      threads: { header: draw('thread.header') },
      typing: { text: hook('typing.text'), view: draw('typing.view') },
      notifications: { allow: hook('notify') },
      links: { clean: (rules) => native.set('link.rules', rules) },
      window: {
        overlay: draw('window.overlay'),
        button: item('window.button'),
        shortcut: (keys, run) => native.shortcut(keys, run),
        pointer: () => native.get('pointer'),
        size: () => native.get('window'),
      },
      huddle: {
        current: () => native.get('huddle'),
        tab(label, fn) {
          draw('huddle.tab')(fn)
          native.set('huddle.tab', String(label))
        },
      },
      settings: { panel: draw('settings.panel') },
      on: (event, fn) => hook(`on.${event}`)(fn),

      toast: act('toast'),
      copy: act('copy'),
      openUrl: act('openUrl'),
      open: {
        channel: act('openChannel'),
        /** `at` is a reply to show. */
        thread: act('openThread'),
        message: act('openMessage'),
        profile: act('openProfile'),
      },
      send: (channel, text, more) => native.act('send', [channel, text, more?.thread]),
      react: (channel, ts, name) => native.act('react', [channel, ts, name]),
      join: act('join'),
      markRead: act('markRead'),
      modal: {
        open(spec) {
          if (typeof spec?.render !== 'function') throw new TypeError('modal.open needs render()')
          const mine = ++modals
          const onSubmit = spec.onSubmit
            ? (fields) => {
                const answer = spec.onSubmit(fields)
                // It may have opened the next dialog.
                if (answer !== false && mine === modals) native.act('closeModal', [])
                return answer
              }
            : undefined
          native.modal({ ...spec, onSubmit })
        },
        close: act('closeModal'),
      },
      menu: (lines) => native.menu(lines),
      /** The text in one of the plugin's `<input>`s. */
      field: (key) => native.get('field', key) ?? '',

      richText: (text) => native.get('richText', text),
      slack: (method, input) => native.request('slack', { method, params: params(input) }),
      async fetch(url, init) {
        const answer = await native.request('fetch', {
          url: String(url),
          method: init?.method ?? 'GET',
          headers: params(init?.headers),
          body: init?.body,
        })
        return {
          status: answer.status,
          ok: answer.status >= 200 && answer.status < 300,
          text: async () => answer.body,
          json: async () => JSON.parse(answer.body),
        }
      },
    }
    return {
      taut,
      ui,
      opt,
      definePlugin: (plugin) => plugin,
    }
  },
}
