# Ruck

A fast native Slack client in Rust, with plugins that load at runtime.

Ruck comes with its own versions of the plugins of [Taut](https://github.com/jeremy46231/taut) by Jeremy Woolley, and takes over your plugin settings from it. Ruck is not Taut, and plugin files written for Taut need changes to run here: see [how to write a plugin](plugins/README.md).

```sh
cargo run --release -- --mock   # try it in a local test workspace, no sign-in
cargo run --release             # sign in to your own workspace
```

Plugins are single TypeScript files. Bundled ones are in [`plugins/`](plugins). Contributor and agent docs are in [AGENTS.md](AGENTS.md).
