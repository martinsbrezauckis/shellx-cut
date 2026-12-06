#!/bin/bash
# Fails when the engine's shipped code starts a program outside the process
# start lock. macOS cannot create a pipe close-on-exec in one step, so a start
# that skips the lock can take a copy of a media pipe. Run on macOS (the lock
# and the macOS start sites only compile there); the compiler resolves the
# calls, so aliases and builder chains are caught. Library and binary targets
# only: test code may start programs directly.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
CLIPPY_CONF_DIR="$here" cargo clippy --locked --manifest-path "$root/app/Cargo.toml" \
  --workspace -- -A clippy::all -D clippy::disallowed_methods
