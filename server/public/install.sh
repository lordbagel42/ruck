#!/bin/sh
# curl -fsSL https://ruck.raygen.dev/install.sh | sh
set -eu

fail() {
    echo "ruck: $*" >&2
    exit 1
}

install_ruck() {
    [ "$(uname -sm)" = "Linux x86_64" ] || fail "This installer requires x86-64 Linux."
    [ "$(id -u)" != 0 ] || fail "Run as your desktop user, without sudo."
    for tool in curl openssl tar sha256sum sed; do
        command -v "$tool" >/dev/null || fail "Install $tool first."
    done

    bin=$HOME/.local/bin
    share=${XDG_DATA_HOME:-$HOME/.local/share}
    mkdir -p "$bin" "$share"
    tmp=$(mktemp -d "$bin/.ruck-install.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM
    server=https://ruck.raygen.dev
    curl -fsS "$server/update/linux-x86_64" -o "$tmp/offer"

    # scripts/update emits one field per line. Authenticate the same payload as the app.
    version=$(sed -nE 's/^ *"version": "([0-9A-Za-z.+-]+)",?$/\1/p' "$tmp/offer")
    build=$(sed -nE 's/^ *"build": ([0-9]+),?$/\1/p' "$tmp/offer")
    hash=$(sed -nE 's/^ *"sha256": "([a-f0-9]{64})",?$/\1/p' "$tmp/offer")
    [ -n "$version" ] && [ -n "$build" ] && [ -n "$hash" ] || fail "No valid Linux release available."
    sed -nE 's|^ *"signature": "([A-Za-z0-9+/=]+)",?$|\1|p' "$tmp/offer" |
        openssl base64 -d >"$tmp/signature"
    printf 'linux-x86_64\n%s\n%s\n%s' "$version" "$build" "$hash" >"$tmp/message"
    cat >"$tmp/key" <<'KEY'
-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEA7KXuDlkSiPMl9jso5C1hVizXkK/WbcYJzk9/Y9b/d7I=
-----END PUBLIC KEY-----
KEY
    openssl pkeyutl -verify -pubin -inkey "$tmp/key" -rawin -in "$tmp/message" \
        -sigfile "$tmp/signature" >/dev/null || fail "Release signature verification failed (requires OpenSSL 3)."

    echo "Downloading Ruck $version (build $build)..."
    curl -fsS "$server/builds/Ruck-$build-linux-x86_64.tar.gz" -o "$tmp/ruck.tar.gz"
    (cd "$tmp" && printf '%s  ruck.tar.gz\n' "$hash" | sha256sum -c --status) ||
        fail "Archive checksum mismatch."
    tar -xzf "$tmp/ruck.tar.gz" -C "$tmp"
    "$tmp/bin/ruck" --version >/dev/null || fail "Check the Linux runtime dependencies in the Ruck README."

    # Desktop launchers may have a different PATH from the user's shell.
    desktop=$tmp/share/applications/app.taut.native.desktop
    escaped=$(printf '%s' "$bin/ruck" | sed 's/%/%%/g; s/[\\`"$]/\\\\&/g; s/[\\&|]/\\&/g')
    sed -i "s|^Exec=ruck %u$|Exec=\"$escaped\" %u|" "$desktop"
    cp -R "$tmp/share/." "$share/"
    mv -fT "$tmp/bin/ruck" "$bin/ruck"
    echo "Installed Ruck. Launch it from your desktop menu or run $bin/ruck"
}

install_ruck
