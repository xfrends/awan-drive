#!/usr/bin/env bash
# Can this computer and an Android tablet (or phone) reach each other through their networks?
#
# Connect the tablet with USB (USB debugging on), turn its Wi-Fi off so it uses mobile data, then:
#   bash scripts/net-probe.sh           this computer <-> the tablet
#   bash scripts/net-probe.sh local     this computer <-> itself (checks the probe)
# USB only starts the program and passes the addresses along; the connection itself goes over the
# network. Needs the NDK in ANDROID_HOME (default ~/Android/Sdk) and `rustup target add
# aarch64-linux-android`. Asks public STUN servers (Google, Cloudflare) for the public addresses.
set -euo pipefail
cd "$(dirname "$0")/.."

sdk="${ANDROID_HOME:-$HOME/Android/Sdk}"
target="${CARGO_TARGET_DIR:-target}"
remote=/data/local/tmp/awan-net-probe
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cargo build -q -p awan-core --example net_probe
host=("$target/debug/examples/net_probe" host)

if [ "${1:-}" = local ]; then
  client=("$target/debug/examples/net_probe" client)
else
  adb="$sdk/platform-tools/adb"
  "$adb" get-state > /dev/null
  bin="$(ls -d "$sdk"/ndk/*/toolchains/llvm/prebuilt/*/bin | tail -1)"
  export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$bin/aarch64-linux-android30-clang"
  export CC_aarch64_linux_android="$bin/aarch64-linux-android30-clang"
  export AR_aarch64_linux_android="$bin/llvm-ar"
  cargo build -q -p awan-core --example net_probe --target aarch64-linux-android
  "$bin/llvm-strip" -o "$work/net_probe" "$target/aarch64-linux-android/debug/examples/net_probe"
  "$adb" push "$work/net_probe" "$remote" > /dev/null
  "$adb" shell chmod 755 "$remote"
  if "$adb" shell ip -4 addr show wlan0 2> /dev/null | grep -q inet; then
    echo "note: the tablet is on Wi-Fi; turn it off to test over mobile data" >&2
  fi
  client=("$adb" shell -T "$remote" client)
fi

# Each program reads what the other one prints.
mkfifo "$work/to-host" "$work/to-client"
timeout 60 "${host[@]}" < "$work/to-host" > "$work/to-client" &
timeout 60 "${client[@]}" < "$work/to-client" | tee "$work/to-host" | grep '^RESULT' || true
wait || true
[ -z "${adb:-}" ] || "$adb" shell rm -f "$remote"
