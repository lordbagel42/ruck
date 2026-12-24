# Ruck

A fast native Slack client in Rust, with plugins that load at runtime.

[Download Ruck for Apple silicon Macs](https://ruck.raygen.dev/download) (macOS 13 or later). Open the disk image and drag Ruck into Applications before launching it. Ruck uses its own signing certificate, so macOS may ask you to review it in System Settings → Privacy & Security.

**Updates are required.** Ruck downloads fixes and features automatically and restarts when safe after 10 seconds of inactivity. Turn off idle restarts in **Preferences → Ruck** to restart manually. Ready updates install on the next launch.

Use the bug or lightbulb button in the top bar to report a bug or request a feature. Check the screenshot for private messages before sending. Ruck stores reports for review. You can adjust diagnostic sharing in **Preferences → Ruck**.

Ruck comes with its own versions of the plugins of [Taut](https://github.com/jeremy46231/taut) by Jeremy Woolley, and takes over your plugin settings from it. Ruck is not Taut, and plugin files written for Taut need changes to run here: see [how to write a plugin](plugins/README.md).

```sh
cargo run --release -- --mock   # try it in a local test workspace, no sign-in
cargo run --release             # sign in to your own workspace
```

Plugins are single TypeScript files. Bundled ones are in [`plugins/`](plugins). Contributor and agent docs are in [AGENTS.md](AGENTS.md).
