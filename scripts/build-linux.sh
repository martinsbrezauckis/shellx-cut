#!/usr/bin/env bash
# Build x86_64 Linux packages on a prepared Linux userspace, including WSL.
# Native UI qualification remains a separate installed-artifact operation.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT="$PWD"

MODE="${1:-release}"
TARGET="x86_64-unknown-linux-gnu"
case "$MODE" in
  debug) TAURI_FLAG=(--debug); CARGO_FLAG=() ;;
  release) TAURI_FLAG=(); CARGO_FLAG=(--release) ;;
  *) echo "usage: $0 [debug|release]" >&2; exit 2 ;;
esac

if [ "$(uname -s)" != Linux ] || [ "$(uname -m)" != x86_64 ]; then
  echo "FAIL: Linux package builds require an x86_64 Linux userspace" >&2
  exit 1
fi

# Dependency preparation is explicit and lock-based; builds never silently run
# an unlocked install or select another Tauri CLI from an inherited UI tree.
if [ ! -f ui/package-lock.json ] || [ ! -f ui/node_modules/.package-lock.json ]; then
  echo "FAIL: prepare UI dependencies with npm --prefix ui ci --no-fund --no-audit" >&2
  exit 1
fi
if [ "$(cargo tauri --version 2>/dev/null)" != 'tauri-cli 2.12.1' ]; then
  echo "FAIL: prepare cargo-tauri 2.12.1 before the Linux package build" >&2
  exit 1
fi
TAURI=(cargo tauri)
if printf '%s\n' "${TAURI_FEATURES:-}" | tr ', ' '\n\n' | grep -qx webdriver-test; then
  echo "FAIL: webdriver-test must not be enabled for shipping Linux builds" >&2
  exit 1
fi

started=$(date +%s)
mtime() { stat -c %Y "$1"; }
assert_no_python_bytecode() {
  local package_root="$1"
  local package_label="$2"
  local unexpected
  unexpected=$(find "$package_root" -type f \( -path '*/__pycache__/*' -o -name '*.pyc' \) -print -quit)
  [ -z "$unexpected" ] || {
    echo "FAIL: $package_label contains generated Python bytecode: $unexpected" >&2
    exit 1
  }
}
agent_doc_paths=$(node scripts/lib/agent-docs.mjs --paths)
agent_doc_count=$(printf '%s\n' "$agent_doc_paths" | wc -l | tr -d ' ')
while IFS= read -r rel; do
  [ -f "$rel" ] || { echo "FAIL: bundled agent doc missing from source: $rel" >&2; exit 1; }
done <<<"$agent_doc_paths"
echo "[build-linux] agent-doc source manifest present ($agent_doc_count files)"

echo "[build-linux] building ui/dist"
(
  cd ui
  npm run build >/dev/null
)
[ -f ui/dist/index.html ] || { echo "FAIL: ui/dist/index.html missing" >&2; exit 1; }
rm -rf app/desktop/fallback/assets
grep -q engine_status app/desktop/fallback/index.html || {
  echo "FAIL: desktop fallback must remain the engine-status airlock" >&2
  exit 1
}

for file in app/perception/py/instruments.py app/perception/py/requirements.txt \
  app/perception/py/requirements-full.txt \
  app/perception/py/safe_numbers.py \
  app/perception/py/generate_reply.py \
  app/perception/py/local_media_io.py \
  app/perception/py/attempt_evidence.py \
  app/perception/py/silence_enhancement.py \
  app/perception/py/native_runtime_models.py app/perception/py/ordinary_speech_models.py \
  app/perception/py/ordinary_speech_paths.py app/perception/py/caption_model_manifest.json \
  app/perception/py/blaze_face_short_range.tflite app/perception/py/matte_runner.py \
  app/perception/py/matanyone_runner.py app/perception/py/siglip_index.py \
  app/perception/py/track_runner.py app/perception/py/ocr_runner.py \
  app/perception/py/translate_runner.py app/perception/py/dub_runner.py \
  app/perception/py/diarize_runner.py app/perception/py/face_runner.py \
  app/perception/py/face_detection_yunet_2023mar.onnx; do
  [ -f "$file" ] || { echo "FAIL: bundled sidecar payload missing: $file" >&2; exit 1; }
done

echo "[build-linux] cargo build $MODE cutd -> $TARGET"
cutd_log=$(cd app && cargo build "${CARGO_FLAG[@]}" -p server --bin cutd --target "$TARGET" 2>&1) || {
  echo "$cutd_log"
  echo "FAIL: cargo build (cutd) failed" >&2
  exit 1
}
echo "$cutd_log"
cutd_bin="app/target/$TARGET/$MODE/cutd"
[ -x "$cutd_bin" ] || { echo "FAIL: $cutd_bin was not produced" >&2; exit 1; }
if echo "$cutd_log" | grep -q 'Compiling '; then
  [ "$(mtime "$cutd_bin")" -ge "$started" ] || { echo "FAIL: fresh cutd build is stale" >&2; exit 1; }
fi
"$cutd_bin" --version
sha256sum "$cutd_bin"

mkdir -p app/desktop/src-tauri/binaries
cp "$cutd_bin" "app/desktop/src-tauri/binaries/cutd-$TARGET"
chmod +x "app/desktop/src-tauri/binaries/cutd-$TARGET"

bundle_root="app/desktop/src-tauri/target/$TARGET/$MODE/bundle"
rm -rf "$bundle_root/deb" "$bundle_root/rpm"
echo "[build-linux] Tauri $MODE packages -> deb,rpm"
# Tauri's updater artifact on Linux is AppImage-based. These native package
# formats are user/install handoffs, so disable the unsupported updater sidecar.
tauri_log=$(cd app/desktop && "${TAURI[@]}" build "${TAURI_FLAG[@]}" \
  --config '{"bundle":{"createUpdaterArtifacts":false}}' \
  --bundles deb,rpm --target "$TARGET" 2>&1) || {
  echo "$tauri_log"
  echo "FAIL: Tauri Linux package build failed" >&2
  exit 1
}
echo "$tauri_log"
if ! printf '%s\n' "$tauri_log" | grep -Eq 'Built application at: .*/shellx-cut$'; then
  echo "FAIL: Tauri selected a non-shell helper as the Linux app executable" >&2
  exit 1
fi

shopt -s nullglob
debs=("$bundle_root"/deb/*.deb)
rpms=("$bundle_root"/rpm/*.rpm)
shopt -u nullglob
[ "${#debs[@]}" -eq 1 ] || { echo "FAIL: expected exactly one .deb" >&2; exit 1; }
[ "${#rpms[@]}" -eq 1 ] || { echo "FAIL: expected exactly one .rpm" >&2; exit 1; }
for package in "${debs[@]}" "${rpms[@]}"; do
  [ "$(mtime "$package")" -ge "$started" ] || { echo "FAIL: stale package: $package" >&2; exit 1; }
  ls -lh "$package"
  sha256sum "$package"
done

manifest_dir=$(mktemp -d)
trap 'rm -rf "$manifest_dir"' EXIT
dpkg-deb -c "${debs[0]}" >"$manifest_dir/deb-files.txt"
dpkg-deb -x "${debs[0]}" "$manifest_dir/deb-root"
assert_no_python_bytecode "$manifest_dir/deb-root" '.deb'
# Clean-machine dependency gate (scripts/lib/linux-elf-needed.mjs): every
# library a shipped ELF links or opens by name must be base-system, part of the
# webview closure, or declared by the package itself, and the declared minimum
# libc must cover the symbol versions the binaries need. A binary that links a
# library the machine lacks never starts and cannot explain why.
dpkg-deb -f "${debs[0]}" Depends >"$manifest_dir/deb-depends.txt"
echo "[build-linux] .deb Depends: $(cat "$manifest_dir/deb-depends.txt")"
echo "[build-linux] .deb Recommends: $(dpkg-deb -f "${debs[0]}" Recommends)"
node scripts/lib/linux-elf-needed.mjs --format deb --depends-file "$manifest_dir/deb-depends.txt" \
  "$manifest_dir/deb-root" || { echo "FAIL: .deb dependency gate failed (see the lines above)" >&2; exit 1; }
deb_shell="$manifest_dir/deb-root/usr/bin/shellx-cut"
[ -x "$deb_shell" ] || { echo "FAIL: .deb is missing the shellx-cut app executable" >&2; exit 1; }
[ ! -e "$manifest_dir/deb-root/usr/bin/verify-updater-signature" ] || {
  echo "FAIL: .deb selected the updater verifier helper as a shipping executable" >&2
  exit 1
}
while IFS= read -r rel; do
  packaged=$(find "$manifest_dir/deb-root" -type f -path "*/agent-docs/$rel" -print -quit)
  [ -n "$packaged" ] || { echo "FAIL: .deb is missing agent-docs/$rel" >&2; exit 1; }
  cmp -s "$rel" "$packaged" || { echo "FAIL: .deb agent-docs/$rel differs from source" >&2; exit 1; }
done <<<"$agent_doc_paths"
command -v rpm2cpio >/dev/null || {
  echo "FAIL: rpm2cpio is required to verify bundled RPM agent docs" >&2
  exit 1
}
command -v cpio >/dev/null || {
  echo "FAIL: cpio is required to verify bundled RPM agent docs" >&2
  exit 1
}
rpm_artifact=$(realpath "${rpms[0]}")
mkdir -p "$manifest_dir/rpm-root"
rpm -K --nosignature "$rpm_artifact" | grep -q 'digests OK' || {
  echo "FAIL: RPM digest verification failed" >&2
  exit 1
}
rpm_cpio="$manifest_dir/package.cpio"
# Ubuntu's rpm2cpio can return 1 for a valid Tauri RPM while still writing the
# complete archive. Verify the RPM digest above, then trust only a non-empty
# archive that cpio can extract and whose bundled docs compare byte-for-byte.
rpm2cpio "$rpm_artifact" >"$rpm_cpio" || true
[ -s "$rpm_cpio" ] || { echo "FAIL: rpm2cpio produced no archive" >&2; exit 1; }
(
  cd "$manifest_dir/rpm-root"
  cpio --quiet -idmu <"$rpm_cpio"
)
assert_no_python_bytecode "$manifest_dir/rpm-root" '.rpm'
rpm -qp --requires "$rpm_artifact" >"$manifest_dir/rpm-requires.txt"
echo "[build-linux] .rpm Requires: $(grep -v '^rpmlib' "$manifest_dir/rpm-requires.txt" | tr '\n' ' ')"
echo "[build-linux] .rpm Recommends: $(rpm -qp --recommends "$rpm_artifact" | tr '\n' ' ')"
node scripts/lib/linux-elf-needed.mjs --format rpm --requires-file "$manifest_dir/rpm-requires.txt" \
  "$manifest_dir/rpm-root" || { echo "FAIL: .rpm dependency gate failed (see the lines above)" >&2; exit 1; }
rpm_shell="$manifest_dir/rpm-root/usr/bin/shellx-cut"
[ -x "$rpm_shell" ] || { echo "FAIL: .rpm is missing the shellx-cut app executable" >&2; exit 1; }
[ ! -e "$manifest_dir/rpm-root/usr/bin/verify-updater-signature" ] || {
  echo "FAIL: .rpm selected the updater verifier helper as a shipping executable" >&2
  exit 1
}
while IFS= read -r rel; do
  packaged=$(find "$manifest_dir/rpm-root" -type f -path "*/agent-docs/$rel" -print -quit)
  [ -n "$packaged" ] || { echo "FAIL: .rpm is missing agent-docs/$rel" >&2; exit 1; }
  cmp -s "$rel" "$packaged" || { echo "FAIL: .rpm agent-docs/$rel differs from source" >&2; exit 1; }
done <<<"$agent_doc_paths"

# AppImage (the Linux in-app update artifact). The deb/rpm above are final; this
# stage only adds the AppImage and never renames or rewrites them. Tauri's own
# updater signature is off here: it would sign the image before the host-stack
# repack below, so only the repacked file may be signed.
version=$(node -p "require('./app/desktop/src-tauri/tauri.conf.json').version")
rm -rf "$bundle_root/appimage"
echo "[build-linux] Tauri $MODE package -> appimage"
appimage_log=$(cd app/desktop && "${TAURI[@]}" build "${TAURI_FLAG[@]}" \
  --config '{"bundle":{"createUpdaterArtifacts":false}}' \
  --bundles appimage --target "$TARGET" 2>&1) || {
  echo "$appimage_log"
  echo "FAIL: Tauri AppImage build failed" >&2
  exit 1
}
echo "$appimage_log"
appimage="$bundle_root/appimage/ShellX Cut_${version}_amd64.AppImage"
appimage_dir="$bundle_root/appimage/ShellX Cut.AppDir"
[ -f "$appimage" ] && [ -d "$appimage_dir" ] || { echo "FAIL: Tauri produced no AppImage/AppDir" >&2; exit 1; }
grep -aq '__TAURI_BUNDLE_TYPE_VAR_APP' "$appimage_dir/usr/bin/shellx-cut" || {
  echo "FAIL: the AppImage's shellx-cut is not marked as an AppImage build (in-app updates need it)" >&2
  exit 1
}
bash scripts/lib/appimage-host-stack.sh "$appimage_dir"
# Repack with the appimage plugin Tauri itself downloaded for this bundle.
appimage_tool="${XDG_CACHE_HOME:-$HOME/.cache}/tauri/linuxdeploy-plugin-appimage.AppImage"
[ -x "$appimage_tool" ] || { echo "FAIL: $appimage_tool is missing after the Tauri AppImage build" >&2; exit 1; }
rm -f -- "$appimage"
(cd "$manifest_dir" && ARCH=x86_64 OUTPUT="$ROOT/$appimage" \
  "$appimage_tool" --appimage-extract-and-run --appdir "$ROOT/$appimage_dir" >"$manifest_dir/appimage-repack.log" 2>&1) || {
  cat "$manifest_dir/appimage-repack.log"
  echo "FAIL: AppImage repack failed" >&2
  exit 1
}
[ -s "$appimage" ] && [ "$(mtime "$appimage")" -ge "$started" ] || { echo "FAIL: repacked AppImage missing or stale" >&2; exit 1; }
# Check the shipped bytes, not the AppDir: extract and compare.
(cd "$manifest_dir" && "$ROOT/$appimage" --appimage-extract >/dev/null)
appimage_root="$manifest_dir/squashfs-root"
cmp -s "$appimage_root/AppRun" "$appimage_dir/AppRun" || { echo "FAIL: AppImage AppRun is not the host-stack entry" >&2; exit 1; }
[ ! -e "$appimage_root/apprun-hooks" ] && [ ! -e "$appimage_root/AppRun.wrapped" ] || {
  echo "FAIL: AppImage still carries the bundled-GTK AppRun hooks" >&2
  exit 1
}
if find "$appimage_root/usr/lib" -maxdepth 1 \( -name 'libgst*' -o -name 'libglib-2.0*' \) | grep -q .; then
  echo "FAIL: AppImage still bundles GStreamer or GLib" >&2
  exit 1
fi
assert_no_python_bytecode "$appimage_root" '.AppImage'
while IFS= read -r rel; do
  packaged=$(find "$appimage_root" -type f -path "*/agent-docs/$rel" -print -quit)
  [ -n "$packaged" ] || { echo "FAIL: .AppImage is missing agent-docs/$rel" >&2; exit 1; }
  cmp -s "$rel" "$packaged" || { echo "FAIL: .AppImage agent-docs/$rel differs from source" >&2; exit 1; }
done <<<"$agent_doc_paths"
ls -lh "$appimage"
sha256sum "$appimage"
# The AppImage is built unsigned here; the release's separate signing step
# signs these exact bytes and writes their signed version/platform identity.
# An unsigned AppImage cannot be offered by the release feed.

echo "[build-linux] OK ($MODE) in $(( $(date +%s) - started ))s"
