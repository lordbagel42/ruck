# Ruck

A fast native Slack client in Rust, with plugins that load at runtime.

[Download Ruck for Apple silicon Macs](https://ruck.raygen.dev/download) (macOS 13 or later). Open the disk image and drag Ruck into Applications before launching it. Ruck uses its own signing certificate, so macOS may ask you to review it in System Settings → Privacy & Security.

## Linux

Install for your user on x86-64 Linux with automatic updates. The installer uses OpenSSL 3 to verify the release and installs the desktop launcher and `~/.local/bin/ruck`.

```sh
curl -fsSL https://ruck.raygen.dev/install.sh | sh
```

Alternatively, choose one of these downloads. For system packages, run the command in the download folder with the filename of the build you just downloaded.

- [Arch Linux package](https://ruck.raygen.dev/download/arch) — `sudo pacman -U ./Ruck-*.pkg.tar.zst`
- [Debian / Ubuntu package](https://ruck.raygen.dev/download/deb) — `sudo apt install ./Ruck-*.deb`
- [Per-user archive](https://ruck.raygen.dev/download/linux) — extract with `mkdir -p ~/.local && tar -xzf Ruck-*-linux-x86_64.tar.gz -C ~/.local`. Include `~/.local/bin` in your desktop session's PATH.

Launch Ruck from the desktop menu or run `ruck --mock` to try a local workspace. The archive uses the system's glibc, OpenSSL 3, ALSA, PipeWire, PulseAudio libraries, Fontconfig, X11 and Wayland libraries, Vulkan loader and GStreamer (base, good, bad and libav). For screen sharing, install xdg-desktop-portal and your desktop's portal backend.

To build on Arch, run `.agents/setup` and then `scripts/package` as a regular user. Install the result with `sudo pacman -U target/package/ruck-*.pkg.tar.zst`.

## Updates

For Arch and Debian packages, repeat the package installation with the new download to upgrade. On macOS and with the per-user Linux archive, Ruck downloads signed updates automatically and restarts when safe after 10 seconds of inactivity. Turn off idle restarts in **Preferences → Ruck** to restart manually. Ready updates install on the next launch.

Use the bug or lightbulb button in the top bar to report a bug or request a feature. Check the screenshot for private messages before sending. Ruck stores reports for review. You can adjust diagnostic sharing in **Preferences → Ruck**.

Ruck comes with its own versions of the plugins of [Taut](https://github.com/jeremy46231/taut) by Jeremy Woolley, and takes over your plugin settings from it. Ruck is not Taut, and plugin files written for Taut need changes to run here: see [how to write a plugin](plugins/README.md).

```sh
cargo run --release -- --mock   # try it in a local test workspace, no sign-in
cargo run --release             # sign in to your own workspace
```

Plugins are single TypeScript files. Bundled ones are in [`plugins/`](plugins). Contributor and agent docs are in [AGENTS.md](AGENTS.md).
