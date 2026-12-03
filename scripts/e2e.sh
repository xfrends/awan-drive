#!/usr/bin/env bash
# End-to-end test of the core against a local S3 server (rclone serve s3). Needs FUSE 3.
set -euo pipefail
cd "$(dirname "$0")/.."
node scripts/fetch-rclone.mjs
export AWAN_RCLONE="$PWD/src-tauri/binaries/rclone-$(rustc -vV | sed -n 's/^host: //p')"
cargo test -p awan-core --test e2e -- --ignored --nocapture
