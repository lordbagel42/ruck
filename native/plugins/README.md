# Writing a plugin for native Taut

A plugin is one `.tsx` file with a default export. Taut runs it in a sandbox: it has no files, no processes and no DOM, it reaches only the hosts and the methods of Slack that it names, and it never sees the user's Slack token.

1. Open Preferences, then Taut, and press **New plugin**. Taut makes the file in your plugin folder and puts the types beside it, so that your editor checks what you write.
2. Turn the plugin on. Each time you save the file, Taut starts it again.
3. If it fails, its row in Preferences shows the error. `console.log` writes to the terminal that Taut runs in.

## A complete example

`Deadlines.tsx` marks messages that name a deadline, and lets you note them.

```tsx
import { definePlugin, opt } from 'taut'

export default definePlugin({
  name: 'Deadlines',
  description: 'Marks messages with a deadline and keeps a list of them',
  authors: ['Ada'],
  category: 'Messages',
  config: {
    word: opt('deadline', 'The word that marks a message'),
  },

  start(taut) {
    const saved = taut.storage.get<Record<string, string>>('saved', {})
    const isMarked = (text: string) =>
      text.toLowerCase().includes(taut.config.word.toLowerCase())

    taut.messages.decorate((message) => {
      if (!isMarked(message.text)) return
      return { tag: { text: saved[message.ts] ?? 'Deadline', color: 'orange' } }
    })

    taut.messages.action({
      label: 'Note the deadline',
      icon: 'clock',
      when: (message) => isMarked(message.text),
      run: (message) =>
        taut.modal.open({
          title: 'When is it?',
          render: () => (
            <input key="date" placeholder="Friday" value={saved[message.ts]} />
          ),
          onSubmit: ({ date }) => {
            if (!date) return false
            saved[message.ts] = date
            taut.storage.set('saved', saved)
            taut.refresh()
          },
        }),
    })
  },
})
```

## Share it

Put the file on the web, for example on GitHub. Others press **Add Plugin** in Preferences, then Taut, and give its address or the file. Taut shows them the name, the description, the `hosts` and the `slack` list before the plugin runs. A plugin with an address also has a button that looks for a new version.

## How it works

- `start` registers functions, and Taut calls them when it needs an answer. Return nothing to leave something as it is.
- Taut keeps each answer until the message, person or channel changes. When an answer changes for another reason, call `taut.refresh()`. When only something you draw changes, call `taut.redraw()`, which costs much less.
- A function that answers must be fast, because the window waits for it. To look something up, start the request, return nothing, and call `taut.refresh()` when the answer is there. `taut.cache` keeps such answers between starts.
- Functions that draw return JSX. The elements are Taut's own (`row`, `col`, `text`, `button`, `input` and more), not HTML.
- When the plugin stops, everything it registered goes away.
- A plugin whose functions fail 5 times in a row stops. The others go on. A function has 150 ms, and one that takes longer counts as 3 failures. A plugin of yours that takes longer to start is turned off.

[taut.d.ts](taut.d.ts) documents each function and element. The plugins in this folder are more examples: `UserPronouns.tsx` is the shortest, `Nicknames.tsx` has a dialog and its own settings, and `ClearURLs.tsx` loads something from the web.

## Plugins that come with Taut

These rules are for the files in this folder:

- Add the name to `bundled!` in `crates/app/src/plugin_ui.rs`, and a test of what it does to `plugin_tests.rs`.
- Keep `enabledByDefault: true` on its own line as it is written here. Taut reads it without running the plugin.
- Check the types and the style from the repository root:

```sh
npx -y -p typescript@5.9 tsc -p native/plugins
npx -y @biomejs/biome@2.6 check --write native/plugins
```
