# Working on Ruck

A Slack client in Rust: the UI is [Rune](https://github.com/anomalyco/rune), plugins are TypeScript in [PsychoScript](https://github.com/anomalyco/psychoscript).

## Run it without Slack

`taut-mock` answers Slack's Web API and socket with a seeded workspace, so the app runs its real code and nobody signs in. Never ask for a Slack account to test something. `--mock` also connects a second, small workspace that is not open; `taut-mock --second` serves only that one. With `--enterprise`, `taut` and `taut-mock` put the workspace into an Enterprise organization: IDs with `W` and `E`, a token for the organization beside the one for the workspace, and methods that refuse one of the two. `crates/mock/src/enterprise.rs` says which refusals people report and which are a guess.

```sh
.agents/setup                                   # once
. ~/.cargo/env
cargo run -- --mock                             # a window, with people talking
cargo run -- --mock --quiet --scene main --snap /tmp/a.png --size 1280x800 --scale 2
cargo run -p taut-mock -- --port 4040           # a server you can control
cargo run -- --connect http://127.0.0.1:4040
cargo test --workspace
cargo fmt --all && cargo clippy --workspace --all-targets
```

`--scene` names a state from `view::SCENES`. A scene starts from a loaded workspace, so its snapshot is always the same. Add a scene for each new view. Look at every snapshot you make. `--script FILE.json`, `--video FILE` and `--tree` also come from Rune. Add `--settle` to wait for pictures and the network, else a snapshot can lack them. Release builds need `--features tooling` for these flags.

Make things happen in a running `taut-mock` with `POST /mock/<action>` and JSON. `channel` takes a name or an ID. `ts` is Slack's string.

| Action | Fields |
| --- | --- |
| `say` | `channel`, `text`, and any message field: `user` (default `UADA`), `thread_ts`, `blocks`, `files`… |
| `react` | `channel`, `ts`, `user`, `name`, `remove` |
| `edit` | `channel`, `ts`, `user`, `text` |
| `delete` | `channel`, `ts` |
| `typing` | `channel`, `user`, `thread_ts` |
| `presence` | `user`, `active` |
| `huddle` | `channel`, `action`: `join` (`user`, `tone` in Hz or `silent`, `muted`, `thread` for a new one), `outside` (a huddle with somebody who has no account), `leave` (`user` or all), `invite` (from `user`), `drop` and `remove` (`user`), `hang` (the media server stops for everybody), `camera` and `share` (`user`, `on`), `end` |
| `event` | any socket event, sent as it is |
| `fail` | `method`, `error`, `times`, `retry_after`: the next calls of a method fail |
| `latency` | `ms`, for every call |
| `trickle` | `rate`: files go out with this many bytes a second, 0 for all at once |
| `network` | `offline` breaks every request and socket until it is false. `lose` with a method does the work and loses the answer. `cut` breaks a file after so many bytes. Both take `times` |
| `disconnect` | none, drops every socket |
| `requests` | none, returns the requests since the last call, without IDs, times and tokens. The first call starts the record |
| `state` | none, returns the calls made, channels and users |

`scripts/measure` measures the optimized app: start, memory, rest, a channel switch, a key and a fling. It fails when a value is over its limit in the table at its top. Run it before you push a change that can cost speed, with nothing else running.

`taut-mock --rush N` lets other people do N things a second: messages, edits, reactions, typing, deletions and replies. The ignored test `long_use` reads on such a server and fails if a scroll position jumps. It prints the memory and the frame times.

`taut-mock --large N` has 100,000 people, 30,000 channels, 15,000 emoji, photos and GIFs of real size, and N new messages a second in `#busy`. The ignored tests `speed_of_the_largest_workspace` and `memory_of_a_long_day` measure on it. Run the last one under `heaptrack` to see what holds the memory. On a Mac, `footprint PID` and `malloc_history PID -allBySize` (start the app with `MallocStackLogging=lite`) tell the same.

The end of `#general` has one message of every common type. The end of `#design` has the rare ones: clips, cards, calls, polls, an email (`--scene design`).

Video and sound need GStreamer on Linux, also in snapshots: `sudo apt-get install gstreamer1.0-{plugins-base,plugins-good,plugins-bad,libav,alsa}`.

Cameras and shared screens are made up in snapshots and tests. `TAUT_FAKE_VIDEO=1` does the same in a real window.

When Slack does something the mock does not, teach the mock first.

On somebody's real workspace, which only its owner can offer you, always set `TAUT_CHANGES_ONLY_IN` to the ID of the one channel that you may write in, or to `none`. Ruck then refuses every other request that is not a plain read (`crates/slack/src/guard.rs`). Never put what you see there into Git, a test or a message.

`scripts/package` builds the optimized app and packs it for Linux into `target/package`: a `.deb`, and a `.tar.gz` for other systems. On macOS it needs `nasm` from Homebrew and makes a `.dmg`; on a Mac satellite, set `STAMP` to the time of the commit. `scripts/cross scripts/package` makes the same `.dmg` on Linux, and `scripts/cross cargo check -p taut` finds what does not compile for a Mac. It publishes nothing. Windows builds from Linux with `g++-mingw-w64-x86-64-posix`: `cargo build --target x86_64-pc-windows-gnu -p taut`.

## See what happened in a real app

`scripts/ruck` reads the traces that the apps of trusted devices send to `ruck.raygen.dev`, at most 10 seconds after something happened. It needs only Python and `TAUT_ADMIN_KEY`, which raygen's orbs have. One press, key or socket message is one trace: the command, each request to Slack with its parameters and answer, each event, and the time until it shows. Start here for a bug report or a question about what the app did.

```sh
scripts/ruck queue --json                  # open, unrated reports, oldest first
scripts/ruck triage ID --revision REV --priority P2 --note "Reason"
scripts/ruck report ID                     # a bug report and what happened before it
scripts/ruck sessions                      # the runs of the app
scripts/ruck find TEXT --range 2h          # spans with this text, such as an ID or a word of a message
scripts/ruck find --name 'conversations.*' --error --min-ms 500
scripts/ruck trace ID                      # all of one action as a tree
scripts/ruck span ID                       # one span with its whole answer
scripts/ruck stats --name users/info       # count, errors and percentiles
scripts/ruck tail                          # what happens now
scripts/ruck sql "select ..."              # all else; --help explains the rest
```

Every command takes `--json`. What it shows is private: messages, names and pictures of real people. Say what you found in general words, and never put it into Git, an issue or another public place.

A huddle has a span for each step (`scripts/ruck find --name 'huddle*'`): `huddle sent` and `huddle received` hold each signaling frame with its SDP, and `huddle step` holds the rest, with the packets of each second. `crates/huddle/src/steps.rs` makes them.

`crates/slack/src/otel.rs` makes the spans. When you add something that can fail or take time, give it a span with `otel::span`, and an error with `fail`. `client.rs` and `engine.rs` do this for each request, command and event already. All text goes through `clean`, which hides credentials; a new kind of credential needs `otel::secret`. To see your own traces, set `TAUT_SERVER` for the app and for `ruck` to a `wrangler dev` of `server/`. A device that is not trusted sends none of this, only the entries of `crates/slack/src/trace.rs`: requests, errors, pages, clicks, shortcuts and more, without anything that people wrote. The user chooses in Preferences, then Ruck, which of them Ruck notes and which go out by themselves (`crates/slack/src/privacy.rs`). A new kind of entry needs a `Topic` and a line in `settings/ruck.rs` that says all that it holds. It also needs its name in `KINDS` of `server/src/index.ts`, and the server must have that before the app ships, because it refuses a whole report with a kind that it does not know. A new name of a span that holds one of these topics belongs in `otel::topic`. `scripts/ruck trust REPORT` trusts the device that sent a report.

## Copy Slack's interface

The goal is a close copy of Slack's current desktop client in its dark theme, and every feature it has. Do not design your own look.

- `scripts/slack-reference TEXT` prints the rules of Slack's live stylesheet whose selector contains `TEXT`. Take sizes, spacing, radii, colours and states from it. Colours are `--dt_color-*` tokens in `.sk-client-theme--dark`.
- `scripts/slack-client/slack-client OUT_DIR [SCENE...]` photographs Slack's real client on the same mock workspace: 41 views in 2 minutes, or one in 10 seconds. It needs `taut-mock` on port 4040. No sign-in, and no request reaches Slack's API. Scenes are in `scenes.mjs`. Make our snapshot at the same size and put the two side by side before you call a view done. raygen's Slack has parts that Slack still tries out (focus mode, the new Activity page) and the rounder cards of macOS 26. To see those, get his list with `CLOUDFLARE_ACCOUNT_ID=2fa4104b17af8808577f12883fa657b1 pnpm dlx wrangler@4 r2 object get taut-native/private/experiments.json --remote --file /tmp/experiments.json`, then run with `EXPERIMENTS=/tmp/experiments.json` and `--mac`. This is the variant to copy. Do not commit the list. With `MOCK` at a `taut-mock --enterprise` and `ENTERPRISE=1`, it signs in to the organization, and prints the token that each method got and what the mock refused.
- `--css SELECTOR` prints the computed style and box of an element, `--steps FILE.mjs` drives the page with Playwright, `--light` and `--size WxH` change the look, `--log` lists each API call and which ones the mock lacks. Add missing answers to the mock when our app needs them, else to `stubs.mjs`.
- `scripts/compare-requests [ACT...]` does the acts of `acts.mjs` in Ruck and compares the requests with a record of Slack's client. Run it after a change of what we send. It fails for a difference that `KNOWN` in `crates/app/src/requests.rs` does not explain. `--record` makes the record again. Add an act for each new kind of request. The mock accepts what Slack may not, so the record shows what Slack's client sends, and not what Slack allows.
- The files belong to Slack. Read values from them. Never commit them, their icons or their pictures: draw icons that match in shape and weight.
- Text is Lato, which Slack uses: 400 for text, 700 for bold, 900 for names and titles.

## Where things live

- `crates/slack`: protocol, sync engine (network threads) and `Store` (UI thread). No UI.
- `crates/huddle`: calls over Amazon Chime, with sound and video. No Slack and no UI. It needs `nasm` to build, and on Linux also `clang` and `libpipewire-0.3-dev`. `linux.rs` takes pictures from cameras and screens on Linux, and `desktop.rs` on macOS and Windows. `effect.rs` hides the room behind the user, for huddles and clips, with a small network (`assets/README.md`).
- `crates/slack/src/magic.rs` signs in with the browser as Slack's desktop app does, and says what is known and what is a guess. To walk the whole path, type the address of a `taut-mock` in the form: its pages stand in for Slack's and for single sign-on, and end in a link that works once. The system opens links in the user's own Ruck only, so give the link to a test one by hand: paste it, or start `taut` again with the same flags and the link at the end. Such a link is a credential: do not log or show it.
- `crates/slack/src/proof.rs` proves with a key of the device that a session was not copied, where a sign-in link asks for it (`dpop=1`). Slack ends such a session at the first request without a proof, so each request with the session goes through `Client::send`, and the socket through `Client::stamp`. A new proof is needed for each redirect and each repeat. `taut-mock --enterprise` binds the session of its link and does the same (`crates/mock/src/bound.rs`); `Mock::ended_sessions` says which request was wrong. Never use the session of a browser: Slack binds it to that browser in another way, and ends it.
- `crates/banner` posts a notification. On macOS it brings its sound along, so that macOS decides whether it plays (Do Not Disturb). Do not play the sound of a notification in the app there.
- `crates/mock`: the test workspace. `chime.rs` is the media server of its huddles.
- `crates/app/src/testing.rs`: `Window` runs the whole app without a screen on its own test workspace. Tests click, type and read back what the server has. `canvas/tests.rs` shows how.
- `crates/plugins`: the plugin host. `api.js` is the `taut` module that plugins import.
- `crates/app`: the window. `state.rs` owns the connection and navigation. Each view module owns its part of the window and a `Ui` struct with its state.
- `plugins/`: the bundled plugins. Policy lives there, mechanism in `crates/plugins` and `crates/app`.

Look up Rune methods in `/tmp/src/rune/docs/api-index.md` before you guess, for example `rg 'El::anchored' /tmp/src/rune/docs/api-index.md`.

## Rules

- Ship small changes without asking. When raygen asks for a small fix or a change of the look, and it is checked, commit it and push it to `main` at once. The push publishes a build to everybody, and he has approved that. Ask first only for a change that is large, risky or hard to undo.
- Speed is the point. The UI thread never does I/O. Nothing runs per frame that can run per change. Rows are virtual, and memoized by `message.revision` and `State::look()`.
- An idle window draws nothing. `poll` returns true only when something visible changed. Each poll may ask for a wake again, so ask for a fixed moment: a time that counts from now differs each time, and all of them wake the app.
- `windows.rs` opens a channel, thread, canvas or list in a window of its own. All windows share one `State`. Before each turn of such a window, its `Views` (page, pane, overlay, lists of messages, menus) take the place of those of the main window, and go back after it. So a view needs no change, but what must differ by window belongs in `Views`. Work that needs the `Tx` of a window goes through `State::post`; `State::ask` does that for its answer. `State::in_window()` tells whether it is one of these windows.
- `desktop.rs` holds what the app does with the desktop: the tray icon, what happens when the window closes, the second start that hands its links to the first, the start at sign-in and the claim of `slack://`. A start with `--data`, `--mock` or `--connect` counts as another app, so tests never meet a real Ruck. `routes.rs` reads Slack's addresses, and every link in the app goes through `State::open_url`; use `State::browse` for what must open in the browser. `menubar.rs` has one table for the menu bar of a Mac and the "☰" menu elsewhere.
- `update.rs` replaces the app with a newer build. Only an app from `scripts/package` knows its build and does this, and only the user's own Ruck. At the start and each minute it asks `https://ruck.raygen.dev/update/PLATFORM`, and loads and checks the archive in the background. The start waits 0.5 seconds for the answer and 6 seconds for the archive, and then opens the new build at once. A slower one takes its place at the next start. `scripts/publish` signs an archive with the secret `TAUT_UPDATE_KEY` and gives it to everybody. `.github/workflows/native.yml` does both for each push to `main`, so do not publish by hand. The old build stays beside a new one until the new one has shown its window and run for 2 minutes. After 2 failed starts in a row the old one comes back, tells the log why, and takes only a later build. A crash before `apply_update` in `main.rs` cannot be undone, so keep that part small. To test it, set `TAUT_UPDATE_SERVER` to a server of your own when you start the app.
- `handover.rs` opens a ready update without a gap, on macOS and Linux: from the button "Update ready, restart", or by itself after 10 seconds without input. It does not do that while something would be lost or move (`is_busy`, `keeps_place`), so add there what a new process cannot bring back. The old window glimmers until the new process has drawn its first frame. The new window shows a picture of the old one until its own page is complete. If the new build ends or hangs, Ruck restarts. The code of the old build does the first half, so a change shows only at the second update.
- `downloads.rs` gets files for the user, also ones that the app makes (`downloads::write`). It has its own progress, pause and retry, and `Client::open_file` can start in the middle of a file.
- A text field that people write sentences in gets its text through `spelling::field`, which adds the spell check and the menu of the field. On Linux the check needs a Hunspell dictionary: `sudo apt-get install hunspell-en-us`.
- The split card shows what `State::split` holds. A view that draws a conversation asks `State::is_split()`, `here()`, `tabs()` and `side_pane()`, not `page` and `pane`, and its keys differ by card. A menu beside a button uses `ui::beside`, because both cards can have the same key.
- Never hold `store_mut()` while you call a plugin, and never hold any store borrow across a call that takes `&mut State`. Clone the `Arc` you need, drop the borrow, then call.
- Read users with `store.user(id)`. A miss is recorded and loaded, and `names_version` grows when it lands.
- Tokens and cookies go only to Slack's hosts. `Client` enforces this. Never log them.
- The app is "Ruck" in everything that a person sees. "Taut" is the [client mod](https://github.com/jeremy46231/taut) by Jeremy Woolley that this repository held before. Ruck has its own versions of Taut's plugins, but does not run plugin files written for Taut, so do not claim that. Some names from before stay, because another one loses what they hold: the folder with the user's data, the entry in the key store, the ID `app.taut.native`, the header `Taut-Key`, and `Taut.app/Contents/MacOS/taut` in the archive of an update, where installed builds look for it. The crates, the variables `TAUT_…` and the module `taut` of the plugins keep their names too.
- The icon of the app is `assets/icons/ruck.icon`, in the format of Apple's Icon Composer, and `scripts/icons` makes the other files from it. Do not use Taut's icons.
- Use colours and text styles from `theme.rs`, and parts from `ui.rs` and `icons.rs`. Colours are functions, such as `theme::bg()`, because light mode changes them. `scripts/theme-names FILE...` updates code that still has the old constants. Colours of the rail and the sidebar are in `s.prefs.chrome()`. Look at `--scene light` too.
- Rune does not shrink items by default. Put `.min_h(0.0)` on each parent above a scroller and `.shrink()` on text that must truncate.
- Tests go beside the code. Test what callers rely on, against the mock where the network matters.
