/**
 * What a Ruck plugin can use.
 *
 * A plugin is one `.tsx` or `.ts` file whose default export is `definePlugin({ … })`. It runs in a
 * sandbox: it has no files, no processes, no browser and no DOM. It cannot read the user's Slack
 * credentials. README.md has a complete example.
 */
declare module 'taut' {
  // ---- the plugin ----

  /** Describes the plugin. `start` runs when the user turns it on, and after an option changes. */
  export function definePlugin<const C extends Config = {}>(
    plugin: Plugin<C>
  ): Plugin<C>

  export interface Plugin<C extends Config = {}> {
    name: string
    /** One line for the settings. */
    description: string
    /**
     * Names. `<@U06UYA5GMB5|Jeremy>` is a name that opens the person's profile in the Hack Club
     * workspace.
     */
    authors: string[]
    category?: 'Messages' | 'Message Box' | 'People' | 'Privacy' | 'App' | 'Fun'
    enabledByDefault?: boolean
    /** Runs only in the Hack Club workspace. */
    hackClubOnly?: boolean
    /** Hosts that `taut.fetch` may reach and pictures may come from, such as `api.example.com`. */
    hosts?: string[]
    /**
     * Methods of Slack that the plugin may call as the user, such as `reactions.get`. `send` needs
     * `chat.postMessage`, `react` needs `reactions.add`, `join` needs `conversations.join` and
     * `markRead` needs `conversations.mark`. Ruck shows this list before someone adds the plugin.
     */
    slack?: string[]
    /** Options for the settings. Write a plain value, or use `opt` to add help. */
    config?: C
    start(taut: Taut<C>): void
  }

  export type Config = Record<string, Option<unknown> | Plain>
  type Plain = boolean | number | string | string[]

  export interface Option<T> {
    readonly option: string
    readonly value: T
  }

  type Widen<T> = T extends boolean
    ? boolean
    : T extends number
      ? number
      : T extends string
        ? string
        : T extends readonly string[]
          ? string[]
          : T

  /** The user's choices, or the defaults. */
  export type Values<C extends Config> = {
    [K in keyof C]: C[K] extends Option<infer T> ? T : Widen<C[K]>
  }

  interface More {
    /** The name in the settings. The default comes from the key: `maxPeople` is "Max people". */
    label?: string
  }

  /** Options with a description. */
  export const opt: {
    /** A switch, number, text or list, by the type of the default. */
    <T extends Plain>(value: T, help?: string, more?: More): Option<Widen<T>>
    number(
      value: number,
      help?: string,
      more?: More & { min?: number; max?: number }
    ): Option<number>
    text(value: string, help?: string, more?: More): Option<string>
    /** A colour as `#rrggbb`. */
    color(value: string, help?: string, more?: More): Option<string>
    /** Text that the settings hide. Its default is empty. */
    secret(help?: string, more?: More): Option<string>
    /** Lines of text. */
    list(value: string[], help?: string, more?: More): Option<string[]>
    /** One of some values. */
    choice<const T extends string>(
      value: NoInfer<T>,
      help: string,
      choices: readonly (T | { value: T; label: string })[],
      more?: More
    ): Option<T>
  }

  // ---- data ----

  export interface User {
    id: string
    /** The name Slack shows. */
    name: string
    /** The name after `@`. */
    handle: string
    realName: string
    displayName: string
    title: string
    pronouns: string
    status: string
    statusEmoji: string
    avatar?: string
    /** Seconds from UTC. */
    tzOffset: number
    isBot: boolean
    isAdmin: boolean
    isGuest: boolean
    deleted: boolean
  }

  export interface Channel {
    id: string
    /** Without `#`. Empty for a DM. */
    name: string
    kind: 'public' | 'private' | 'dm' | 'group'
    topic: string
    purpose: string
    /** The other person in a DM. */
    user?: string
    isMember: boolean
    isArchived: boolean
    /** The user cannot post here. */
    isReadOnly: boolean
    unread: boolean
    mentions: number
    /** The timestamp of the last message that the user read. */
    lastRead: string
    members?: number
    /** Who may post, where the channel limits it. */
    posting?: Limit
    /** Who may reply in threads, where the channel limits it. */
    replying?: Limit
  }

  export interface Limit {
    /** Slack's role names, such as `admin`. */
    roles: string[]
    users: string[]
  }

  export interface Message {
    /** The timestamp, which is also the message's ID in its channel. */
    ts: string
    channel: string
    /** Slack's markup, with `<@U…>` for people and `<https://…|text>` for links. */
    text: string
    user?: string
    bot?: string
    app?: string
    appName?: string
    botIcon?: string
    /** The name that a bot gave itself for this message. */
    username?: string
    subtype?: string
    /** The first message of the thread, for a reply or the first message itself. */
    thread?: string
    replies: number
    /** The timestamp of the newest reply, on the first message of a thread. */
    lastReply?: string
    files: number
    edited: boolean
    /** Only the user sees it. */
    ephemeral: boolean
    reactions: Reaction[]
    /** Addresses of the music players in link previews. */
    players?: string[]
    /** What the app that posted attached for programs. New messages can come without it. */
    metadata?: { event_type: string; event_payload: Record<string, unknown> }
    /** The small print on the last line, such as `Sent using …`. */
    footer?: string
  }

  export interface Reaction {
    name: string
    count: number
    /** Slack leaves people out when there are many. */
    users: string[]
  }

  /** What the window shows. */
  export interface Place {
    channel?: string
    /** The first message of the open thread. */
    thread?: string
  }

  /** What the user sends, beside its text. */
  export interface Outgoing extends Place {
    files: number
    /** The reply goes to the channel too. */
    broadcast: boolean
    /** Slack sends it later. */
    scheduled: boolean
    /** It is a slash command. Only the answer `false` counts then. */
    command: boolean
  }

  /** `muted`, `red`, `orange`, `green`, `blue`, or `#rrggbb`. */
  export type Color =
    | 'muted'
    | 'red'
    | 'orange'
    | 'green'
    | 'blue'
    | `#${string}`

  /** A small label beside a name. Text alone is a muted label. */
  export type Tag =
    | string
    | {
        text: string
        color?: Color
        help?: string
        /** Fills the background. */
        chip?: boolean
        /** Puts it after the time of a message, not after the name. */
        afterTime?: boolean
      }

  type Maybe<T> = T | null | undefined | false | void

  export interface Decoration {
    /** Leaves the message out. */
    hidden?: boolean
    dim?: boolean
    /** Beside the time. */
    tag?: Maybe<Tag>
    tags?: Tag[]
    /** A line under the message. */
    note?: Maybe<string>
    /** Shows the message as sent by this user. */
    user?: string
    /** Shows this name in place of the sender's. */
    name?: string
    /** Underlines the sender's name. */
    underline?: Color
    /** Holds link previews until the user presses a button with this text. */
    holdPreviews?: string
    /** Leaves out the small print on the last line. */
    hideFooter?: boolean
    /** A small picture on the corner of the sender's picture. */
    badge?: { user?: string; image?: string; label: string }
  }

  export interface Item<T> {
    label: string | ((target: T) => Maybe<string>)
    icon?: IconName | ((target: T) => IconName)
    /** Whether to show it. It always shows without this. */
    when?(target: T): unknown
    /** Whether a button shows as turned on. */
    active?(target: T): unknown
    run(target: T): unknown
  }

  // ---- the API ----

  /**
   * Most of these take a function that answers a question. The app keeps each answer until the
   * message, person or channel changes. When an answer changes for another reason, such as a
   * request that finished, call `taut.refresh()`.
   *
   * Return nothing to leave something as it is. A function must be fast: it runs while the window
   * draws. Start slow work, return, and refresh when it is done.
   */
  export interface Taut<C extends Config = {}> {
    /** The plugin's options. The plugin starts again when one changes. */
    readonly config: Values<C>

    /** Values that stay on this computer. */
    storage: {
      get<T>(key: string, fallback: T): T
      get<T = unknown>(key: string): T | undefined
      /** `undefined` removes the key. */
      set(key: string, value: unknown): void
    }
    /** Looked-up answers that stay on this computer. `ttl` is in milliseconds. */
    cache<T>(
      name: string,
      options: { ttl: number; max?: number }
    ): {
      get(key: string): T | undefined
      set(key: string, value: T): void
    }

    /** Asks every question again. Call it only when an answer changed. */
    refresh(): void
    /** Draws the plugin's own interface again, and asks nothing. This costs much less. */
    redraw(): void

    /** The user's own ID. */
    me(): string
    team(): { id: string; name: string }

    users: {
      /** A user that is not loaded gives null. The app loads it and asks again. */
      get(id: string): User | null
      /** The loaded users. */
      all(): User[]
      isActive(id: string): boolean
      /** Whether you set yourself to away. */
      isAway(): boolean
    }

    channels: {
      get(id: string): Channel | null
      all(): Channel[]
      current(): Place
      /** Another name for a channel. */
      name(answer: (channel: Channel) => Maybe<string>): void
      /** A name for a channel that Slack does not show the user. */
      missing(answer: (id: string) => Maybe<string>): void
      /** Blurs a channel's name and its messages in lists, by some points. */
      blur(
        answer: (channel: Channel) => Maybe<{ name?: number; text?: number }>
      ): void
      badge(answer: (channel: Channel) => Maybe<Tag>): void
      /** Draws in the channel's header. */
      header(draw: (channel: Channel) => Node): void
      /** The number of members that the header shows. */
      count(answer: (channel: Channel) => Maybe<number>): void
      /** More results for `#` in the message box. */
      find(
        answer: (query: string) => Maybe<{ id: string; name: string }[]>
      ): void
      menu(item: Item<Channel>): void
    }

    members: {
      /** Another name for a person, everywhere. */
      name(answer: (user: User) => Maybe<string>): void
      badge(answer: (user: User) => Maybe<Tag>): void
      menu(item: Item<User>): void
      /** Draws in the person's profile. */
      profile(draw: (user: User) => Node): void
    }

    messages: {
      /** A loaded message. */
      get(channel: string, ts: string): Message | null
      /** All that a loaded message says, with the text of the blocks that apps send. */
      body(message: { channel: string; ts: string }): string
      decorate(answer: (message: Message) => Maybe<Decoration>): void
      /** Draws under the message. */
      footer(draw: (message: Message) => Node): void
      /** Changes the text that shows. For words and patterns, `replace` costs much less. */
      text(answer: (text: string, message: Message) => Maybe<string>): void
      /** Replaces words in all messages. A new call replaces the rules of the last. */
      replace(rules: TextRule[]): void
      /** A button in the message's toolbar. */
      action(item: Item<Message>): void
      /** Draws beside each reaction. */
      reactions(draw: (reaction: Reaction) => Node): void
      /** A button after the reactions of a message that has some. */
      reactionButton(item: Item<Message>): void
      /** Runs before the user's reaction goes out. Return `true` when the plugin did it. */
      onReact(answer: (message: Message, name: string) => boolean | void): void
    }

    composer: {
      button(item: Item<Place>): void
      /** Draws above the message box. */
      banner(draw: (place: Place, text: string) => Node): void
      /** Draws in place of the message box. */
      replace(draw: (place: Place) => Node): void
      /**
       * Runs before a message goes out. Return other text to send that, `false` to stop, `true`
       * when the plugin sent it, or a question for the user.
       */
      onSend(
        answer: (
          text: string,
          outgoing: Outgoing
        ) =>
          | string
          | boolean
          | { title: string; text: string; ok?: string }
          | null
          | undefined
          | void
      ): void
      /** Return `false` to tell nobody that the user types. */
      onTyping(answer: (place: Place) => boolean | void): void
      /** Return `false` to keep unsent text on this computer. Slack saves it for other devices. */
      onDraft(answer: (place: Place) => boolean | void): void
      /** Another name for a file that the user uploads. */
      onUpload(answer: (name: string) => Maybe<string>): void
      /** Puts text at the caret. */
      insert(text: string): void
      /** Puts a message in Slack's markup in a message box, if that box is empty. */
      fill(place: Place & { channel: string }, text: string): void
      /** Empties a message box. */
      clear(place: Place & { channel: string }): void
    }

    threads: {
      /** Draws in the thread's header. */
      header(draw: (place: Place) => Node): void
    }

    typing: {
      /** The text for people who type. */
      text(answer: (names: string[]) => Maybe<string>): void
      /** Draws the line of people who type. */
      view(draw: (people: { id: string; name: string }[]) => Node): void
    }

    notifications: {
      /** Return `false` to stay quiet about a message. */
      allow(answer: (message: Message) => boolean | void): void
    }

    links: {
      /** Removes parts of links that the user sends. */
      clean(rules: LinkRule[]): void
    }

    window: {
      /** Draws over the whole window. The pointer goes through where nothing is. */
      overlay(draw: () => Node): void
      /** A button at the top of the window. */
      button(item: Item<Place>): void
      /** Runs a function for keys such as `mod+shift+p`. `mod` is Cmd on a Mac and Ctrl elsewhere. */
      shortcut(keys: string, run: () => unknown): void
      pointer(): { x: number; y: number }
      size(): { width: number; height: number }
    }

    huddle: {
      /** The huddle that the user is in. `taut.on('huddle', …)` tells what happens in it. */
      current(): Huddle | null
      /** Adds a tab beside the huddle's thread. It scrolls, and starts at its end. */
      tab(label: string, draw: () => Node): void
    }

    settings: {
      /** Draws under the plugin's options. */
      panel(draw: () => Node): void
    }

    /** Runs a function when something happens. */
    on<E extends keyof Events>(
      event: E,
      run: (event: Events[E]) => unknown
    ): void
    /** Slack's own events that Ruck has no use for, such as `view_opened`. */
    on(event: string, run: (event: any) => unknown): void

    toast(text: string): void
    copy(text: string): void
    /** Opens a web address in the browser. */
    openUrl(url: string): void
    open: {
      channel(id: string): void
      /** `reply` is a message in the thread to show. */
      thread(channel: string, root: string, reply?: string): void
      message(channel: string, ts: string): void
      profile(user: string): void
    }

    /** Sends a message as the user, in Slack's markup. */
    send(channel: string, text: string, more?: { thread?: string }): void
    /** Adds the user's reaction, or removes it. */
    react(channel: string, ts: string, name: string): void
    join(channel: string): void
    markRead(channel: string): void

    modal: {
      open(modal: {
        title: string
        render(): Node
        /** The text on the button that submits. */
        submit?: string
        /** Makes that button red. */
        danger?: boolean
        /**
         * Gets the text in each `<input>` by its key, and the dialog closes. Return `false` to keep
         * it open.
         */
        onSubmit?(fields: Record<string, string>): unknown
      }): void
      close(): void
    }
    /** Opens a menu at the button that the user pressed. */
    menu(lines: { label: string; emoji?: string; run(): unknown }[]): void
    /** The text in one of the plugin's inputs. */
    field(key: string): string

    /**
     * Calls a method in the plugin's `slack` list as the user. It rejects when Slack answers with an error.
     * Methods about sign-in are not available. A name with a slash, such as `users/info`, is a
     * lookup in the service that Slack's own app uses for people and channels.
     */
    slack<T = any>(method: string, params?: Record<string, unknown>): Promise<T>
    /** Turns Slack's markup into the `rich_text` block that some methods take. */
    richText(text: string): object
    /** Reaches a host in the plugin's `hosts`. */
    fetch(
      url: string,
      init?: {
        method?: string
        headers?: Record<string, string>
        body?: string
      }
    ): Promise<{
      status: number
      ok: boolean
      text(): Promise<string>
      json<T = any>(): Promise<T>
    }>

    /** Turns on a way the app itself can work. */
    set<K extends keyof Settings>(name: K, value: Settings[K]): void
  }

  export interface Settings {
    /** Puts the message box and its buttons on one line. */
    'composer.slim': boolean
    /** Buttons to leave out of the message box. */
    'composer.hidden': string[]
    /** Formats Markdown while the user types. */
    'composer.markdown': boolean
    /** How a reply offers to go to the channel too. */
    'composer.broadcast': 'button' | 'checkbox' | 'hidden'
    /** How much of the sidebar the pointer makes sharp again, where `channels.blur` blurs it. */
    'sidebar.reveal': 'list' | 'section' | 'channel'
    /** Hides the marks of VIPs. */
    'vip.hidden': boolean
  }

  export interface Events {
    /** The workspace is loaded. */
    ready: void
    /** Another channel or thread opened. */
    open: Place
    message: Message
    change: Message
    delete: { channel: string; ts: string }
    reaction: {
      channel: string
      ts: string
      name: string
      user: string
      added: boolean
    }
    typing: { channel: string; user: string }
    presence: { users: string[]; active: boolean }
    /** Something happened in the huddle that the user is in. */
    huddle: HuddleChange
  }

  export interface Huddle {
    id: string
    channel: string
    /** Empty where nobody gave it one. */
    topic: string
    /** The ID of its background. */
    theme: string
    /** The language of its captions, such as `en-US`. */
    language: string
    /** IDs of the people who are in it, have their camera on, or share their screen. */
    people: string[]
    cameras: string[]
    sharing: string[]
    /** Slack's word for the state of each invitation, by user ID: `pending` or `declined`. */
    invites: Record<string, string>
    /** The same for those who asked to be let in: `pending`, `accepted` or `expired`. */
    knocks: Record<string, string>
  }

  export type HuddleChange =
    /** The user came in, or left. */
    | { type: 'enter' | 'exit' }
    /** A person came in or left, also the user. */
    | { type: 'join' | 'leave'; user: string }
    /** Its topic, theme, language, invitations, cameras or screens changed. */
    | { type: 'room'; by?: string; before: Huddle; now: Huddle }
    /** `by` muted or removed `user`. */
    | { type: 'mute' | 'kick'; by: string; user: string }
    | { type: 'reaction'; user: string; emoji: string }
    /** A sticker on a person's picture, such as `raised_hand`. It is null when it goes. */
    | { type: 'sticker'; user: string; emoji: string | null }
    /** The captions started or stopped. `at` is in Unix milliseconds. */
    | {
        type: 'transcription'
        on: boolean
        language: string | null
        at: number
      }

  export interface TextRule {
    /** Whole words or phrases. */
    words?: string[]
    /** A regular expression, without look-ahead or look-behind. */
    pattern?: string
    /** The text to show. The default is `•`. */
    with?: string
    /** Shows `with` once for each character, and keeps spaces. */
    each?: boolean
    /** With `each`, keeps the first or last letter of each word. */
    keepFirst?: boolean
    keepLast?: boolean
    caseSensitive?: boolean
  }

  /** Every pattern is a regular expression, without look-ahead or look-behind. */
  export interface LinkRule {
    /** The links it applies to. The default is all. */
    url?: string
    /** Names of parameters to remove. */
    params?: string[]
    except?: string[]
    /** Parts of the address to remove. */
    cut?: string[]
  }

  // ---- interface ----

  /** What a function that draws can return. */
  export type Node =
    | Element
    | string
    | number
    | boolean
    | null
    | undefined
    | void
    | Node[]

  export interface Element {
    readonly __element: unique symbol
  }

  /** Builds elements without JSX: `ui.row({ gap: 4 }, [ui.icon({ name: 'lock' })])`. */
  export const ui: {
    [K in keyof Tags]: (...args: (Tags[K] | Node)[]) => Element
  }

  /** Points, `'full'`, or a share of the parent such as `'50%'`. */
  type Size = number | 'full' | `${number}%`

  /**
   * A colour of the app's theme, so that a plugin fits light and dark. `strong`, `text` and
   * `text-secondary` are for text. `raised`, `hover` and `selected` are backgrounds.
   */
  type Paint =
    | Color
    | 'bg'
    | 'raised'
    | 'text'
    | 'strong'
    | 'text-secondary'
    | 'border'
    | 'hover'
    | 'press'
    | 'selected'
    | 'primary'
    | 'danger'

  export interface Props {
    /** Names an item in a list, so that it keeps its state when the list changes. */
    key?: string | number
    w?: Size
    h?: Size
    minW?: number
    maxW?: number
    minH?: number
    maxH?: number
    /** Takes the space that is left. */
    grow?: number
    /** Can become smaller than its content. Use it with `truncate`. */
    shrink?: boolean
    pad?: number
    px?: number
    py?: number
    pt?: number
    pr?: number
    pb?: number
    pl?: number
    m?: number
    mx?: number
    my?: number
    mt?: number
    mr?: number
    mb?: number
    ml?: number
    opacity?: number
    /** What it is, for screen readers. */
    role?: string
    label?: string
    /** A tooltip. */
    help?: string
    fill?: Paint
    /** The background under the pointer, and while it is pressed. */
    hover?: Paint
    press?: Paint
    border?: Paint
    borderWidth?: number
    radius?: number
    clip?: boolean
    /** Distance from the sides of the parent. The item leaves the flow. */
    pin?: { top?: number; right?: number; bottom?: number; left?: number }
    cursor?: 'pointer' | 'default' | 'text'
    rotate?: number
    scale?: number
    onPress?(): unknown
    onHover?(over: boolean): unknown
  }

  export interface BoxProps extends Props {
    gap?: number
    align?: 'start' | 'center' | 'end' | 'stretch'
    justify?: 'start' | 'center' | 'end' | 'between'
    center?: boolean
    wrap?: boolean
    scrollY?: boolean
    scrollX?: boolean
    children?: Node
  }

  export interface TextProps extends Props {
    color?: Paint
    size?: number
    weight?: 400 | 500 | 600 | 700
    lineHeight?: number
    mono?: boolean
    /** Continues on the next line. */
    wrap?: boolean
    /** Ends in `…` where it does not fit. */
    truncate?: boolean
    maxLines?: number
    selectable?: boolean
    textAlign?: 'start' | 'center' | 'end'
    children?: Node
  }

  export interface InputProps extends Props {
    /** The name for `taut.field(key)` and a dialog's `onSubmit`. */
    key: string
    /** The first text. A new value replaces the text. */
    value?: string
    placeholder?: string
    /** More than 1 gives a box that keeps new lines. */
    lines?: number
    secret?: boolean
    autofocus?: boolean
    onChange?(event: { text: string }): unknown
    /** The user pressed Enter. */
    onSubmit?(event: { text: string }): unknown
    onBlur?(event: { text: string }): unknown
  }

  export interface ButtonProps extends Props {
    icon?: IconName
    /** `plain` has an edge, and `ghost` has none. */
    look?: 'plain' | 'ghost' | 'primary' | 'danger'
    small?: boolean
    /** Shows it as turned on. */
    active?: boolean
    disabled?: boolean
    children?: Node
  }

  export interface Tags {
    /** Items beside each other. */
    row: BoxProps
    /** Items below each other. */
    col: BoxProps
    /** Items on top of each other. */
    box: BoxProps
    /** Empty space that grows. */
    spacer: Props
    text: TextProps
    button: ButtonProps
    input: InputProps
    /** A person's picture. */
    avatar: Props & { user: string; size?: number; round?: boolean }
    /** A picture from Slack or from one of the plugin's `hosts`. */
    image: Props & {
      url: string
      w: number
      h: number
      /** The left, top, width and height of a part of the picture. */
      crop?: [number, number, number, number]
      pixelated?: boolean
    }
    icon: Props & { name: IconName; size?: number; color?: Paint }
    /** A standard or custom emoji by its name. */
    emoji: Props & { name: string; size?: number }
  }

  export type IconName =
    | 'bell'
    | 'bell-off'
    | 'bold'
    | 'bolt'
    | 'check'
    | 'clock'
    | 'close'
    | 'code'
    | 'compose'
    | 'copy'
    | 'down'
    | 'edit'
    | 'external'
    | 'eye'
    | 'eye-off'
    | 'file'
    | 'filter'
    | 'glasses'
    | 'hash'
    | 'help'
    | 'info'
    | 'italic'
    | 'left'
    | 'link'
    | 'list'
    | 'lock'
    | 'mention'
    | 'more'
    | 'mute'
    | 'paperclip'
    | 'people'
    | 'person'
    | 'pin'
    | 'plus'
    | 'quote'
    | 'retry'
    | 'right'
    | 'search'
    | 'send'
    | 'settings'
    | 'smile'
    | 'star'
    | 'text'
    | 'thread'
    | 'trash'
    | 'up-down'
}

declare namespace JSX {
  type Element = import('taut').Element
  type IntrinsicElements = import('taut').Tags
  interface ElementChildrenAttribute {
    children: unknown
  }
  type ElementType = string | ((props: any) => import('taut').Node)
}

declare function setTimeout(run: () => unknown, ms?: number): number
declare function clearTimeout(timer: number | null | undefined): void
declare function setInterval(run: () => unknown, ms?: number): number
declare function clearInterval(timer: number | null | undefined): void
/** Writes to the log of the app. */
declare const console: {
  log(...values: unknown[]): void
  warn(...values: unknown[]): void
  error(...values: unknown[]): void
}
