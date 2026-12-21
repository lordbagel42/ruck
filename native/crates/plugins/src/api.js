// The `taut` module that every plugin imports. The host evaluates this file once in each plugin's
// VM and passes its native functions in. Types and docs for authors: native/plugins/taut.d.ts
return {
  create(native, ui) {
    const hook = (name) => (fn) => {
      if (typeof fn !== 'function') throw new TypeError(`${name} needs a function`)
      native.hook(name, fn)
    }
    const item = (place) => (spec) => {
      if (typeof spec?.run !== 'function') throw new TypeError(`${place} needs run()`)
      native.item(place, spec)
    }
    const act = (name) => (...args) => native.act(name, args)

    const option = (type) => (value, label, more) => ({
      ...more,
      option: type,
      value,
      label: label ?? '',
    })
    const opt = Object.assign(option('auto'), {
      number: option('number'),
      text: option('text'),
      choice: (value, label, choices) => ({
        option: 'choice',
        value,
        label: label ?? '',
        choices,
      }),
    })

    let saved = null
    const load = () => (saved ??= native.load() ?? {})
    const storage = {
      get: (key, fallback) => load()[key] ?? fallback,
      set(key, value) {
        if (value === undefined) delete load()[key]
        else load()[key] = value
        native.save(load())
        native.act('refresh', [])
      },
    }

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
      refresh: act('refresh'),
      set: (name, value) => native.set(name, value),

      me: () => native.get('me'),
      users: { get: (id) => native.get('user', id), all: () => native.get('users') },
      channels: {
        get: (id) => native.get('channel', id),
        current: () => native.get('place'),
        name: hook('channel.name'),
        badge: hook('channel.badge'),
        header: hook('channel.header'),
        menu: item('channel.menu'),
      },
      members: {
        name: hook('member.name'),
        badge: hook('member.badge'),
        menu: item('member.menu'),
        profile: hook('member.profile'),
      },
      messages: {
        get: (channel, ts) => native.get('message', channel, ts),
        decorate: hook('message.decorate'),
        footer: hook('message.footer'),
        text: hook('message.text'),
        replace: (rules) => native.set('text.rules', rules),
        action: item('message.action'),
        reactions: hook('reaction.extra'),
      },
      composer: {
        button: item('composer.button'),
        banner: hook('composer.banner'),
        onSend: hook('composer.send'),
        onTyping: hook('composer.typing'),
        onUpload: hook('composer.upload'),
        insert: act('insert'),
      },
      typing: { text: hook('typing.text') },
      links: { clean: (rules) => native.set('link.rules', rules) },
      window: { overlay: hook('window.overlay') },
      settings: { panel: hook('settings.panel') },
      on: (event, fn) => hook(`on.${event}`)(fn),

      toast: act('toast'),
      copy: act('copy'),
      openUrl: act('openUrl'),
      open: {
        channel: act('openChannel'),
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
          native.modal(spec)
        },
        close: act('closeModal'),
        /** The text of a `ui.input` with this key. */
        value: (key) => native.get('field', key) ?? '',
      },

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
