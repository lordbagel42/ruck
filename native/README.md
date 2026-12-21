# Native Taut

A fast native Slack client with plugins that load at runtime.

```sh
cargo run --release -- --mock   # try it in a local test workspace, no sign-in
cargo run --release             # sign in to your own workspace
```

Plugins are single TypeScript files. Bundled ones are in [`plugins/`](plugins). Contributor and agent docs are in [AGENTS.md](AGENTS.md).
