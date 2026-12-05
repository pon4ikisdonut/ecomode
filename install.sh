#!/usr/bin/env sh
set -eu

cargo build --release

if [ "${1:-}" = "--system" ] || [ "$(id -u)" = "0" ]; then
    install -Dm755 target/release/ecomode /usr/local/bin/ecomode
    echo "Установлено в /usr/local/bin/ecomode"
else
    mkdir -p "$HOME/.local/bin"
    install -Dm755 target/release/ecomode "$HOME/.local/bin/ecomode"
    echo "Установлено в $HOME/.local/bin/ecomode"
fi
