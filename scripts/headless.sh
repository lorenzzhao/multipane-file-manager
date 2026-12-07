#!/usr/bin/env bash
# Runs a command (default: the self-test) with GTK on a private Broadway display, a private
# D-Bus session and private config/data/runtime folders, so nothing opens on the real desktop and
# nothing of the user's (Trash, GVfs mounts, settings, clipboard) is touched.
#
#   scripts/headless.sh                       # MPFM_SELFTEST=1 cargo run -p app-gtk
#   scripts/headless.sh <command> [args...]   # any other command, e.g. cargo test --workspace
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
sandbox=$(mktemp -d)
display=$((20 + RANDOM % 60))
cleanup() {
  kill "${broadway:-0}" 2>/dev/null || true
  # The private GVfs may have left its FUSE folder mounted.
  for m in "$sandbox"/run/gvfs "$sandbox"/run/doc; do fusermount3 -uz "$m" 2>/dev/null || fusermount -uz "$m" 2>/dev/null || true; done
  rm -rf "$sandbox" 2>/dev/null || true
}
trap cleanup EXIT
mkdir -p "$sandbox"/{run,data,config,cache,home}
chmod 700 "$sandbox/run"
export GDK_BACKEND=broadway BROADWAY_DISPLAY=":$display"
export XDG_RUNTIME_DIR="$sandbox/run" XDG_DATA_HOME="$sandbox/data" XDG_CONFIG_HOME="$sandbox/config" XDG_CACHE_HOME="$sandbox/cache"
export HOME="$sandbox/home"
gtk4-broadwayd ":$display" >/dev/null 2>&1 &
broadway=$!
sleep 1
# Keep the real Cargo and rustup folders: they live under the real home.
export CARGO_HOME="${CARGO_HOME:-$(eval echo ~"$(id -un)")/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$(eval echo ~"$(id -un)")/.rustup}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
cd "$root"
if [ $# -eq 0 ]; then
  set -- env MPFM_SELFTEST=1 cargo run -q -p app-gtk
fi
dbus-run-session -- "$@"
