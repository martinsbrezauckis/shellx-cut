#!/usr/bin/env bash
# Turns Tauri's AppImage AppDir into one that runs on the host's media stack.
#
# WHY. Screen recording needs the host's GStreamer PipeWire plugin
# (pipewiresrc), its v4l2 and PulseAudio plugins and the PipeWire client the
# desktop runs. Those plugins are built against the host's GStreamer and GLib.
# The AppDir Tauri makes (linuxdeploy + its GTK plugin) bundles the build
# system's GTK, GLib and GStreamer libraries and an AppRun that points
# GStreamer at a plugin folder inside the image, so on a newer desktop the host
# plugins either are never searched or fail to load against the older bundled
# GLib (measured on Ubuntu 26.04: `undefined symbol: g_sort_array`, then
# `MOUNT_2_40 not found` for the bundled libmount). Mixing the two stacks
# cannot be made safe one library at a time.
#
# RULE. The image carries WebKitGTK and the libraries only WebKitGTK uses
# (KEEP below, matched on the file name); every other bundled library is
# removed, so GTK, GLib, GStreamer, PipeWire and their dependencies come from
# the host exactly as for the .deb/.rpm (whose dependency lists name them).
# The GTK plugin's hook, module folders and AppRun pair are replaced by a
# minimal AppRun that sets only APPDIR and LD_LIBRARY_PATH (WebKit's helper
# processes find the bundled WebKit through it) and leaves the host's
# GStreamer, Python, Qt and PATH settings untouched for every child process.
# It also gives an in-app update's restart a clean environment (see AppRun).
#
# Usage: appimage-host-stack.sh <AppDir>

set -euo pipefail

appdir="${1:?usage: appimage-host-stack.sh <AppDir>}"
lib="$appdir/usr/lib"
[ -x "$appdir/usr/bin/shellx-cut" ] || { echo "FAIL: $appdir has no usr/bin/shellx-cut" >&2; exit 1; }
[ -x "$appdir/usr/bin/cutd" ] || { echo "FAIL: $appdir has no usr/bin/cutd" >&2; exit 1; }
[ -d "$lib" ] || { echo "FAIL: $appdir has no usr/lib" >&2; exit 1; }

# WebKitGTK 4.1 and JavaScriptCore, the ICU, libxml2 and libjpeg sonames they
# were built against, and the libraries only WebKit loads. Other distributions
# ship other sonames of these (Fedora 44: libjpeg.so.62, libxml2.so.16, a newer
# ICU), so without them WebKit does not start there.
KEEP='^lib(webkit2gtk-4\.1|javascriptcoregtk-4\.1|icu(data|i18n|uc)|harfbuzz-icu|hyphen|enchant-2|manette-0\.2|webpdemux|xml2|jpeg)\.so'

kept=0
removed=0
shopt -s nullglob
for file in "$lib"/*.so*; do
  name="${file##*/}"
  if [[ "$name" =~ $KEEP ]]; then
    kept=$((kept + 1))
  else
    rm -f -- "$file"
    removed=$((removed + 1))
  fi
done
shopt -u nullglob
[ "$kept" -gt 0 ] || { echo "FAIL: no WebKitGTK library found in $lib" >&2; exit 1; }

# GTK, GIO and GdkPixbuf modules and GLib schemas belong to the host's GTK now.
rm -rf -- "$lib/gtk-3.0" "$lib/gdk-pixbuf-2.0" "$lib/gio" "$lib/girepository-1.0" \
  "$lib/gstreamer-1.0" "$appdir/usr/share/glib-2.0/schemas"
rm -rf -- "$appdir/apprun-hooks"
rm -f -- "$appdir/AppRun.wrapped"

cat > "$appdir/AppRun" <<'APPRUN'
#!/bin/sh
# ShellX Cut AppImage entry. GTK, GLib, GStreamer and PipeWire come from the
# host (as for the .deb/.rpm); the image carries WebKitGTK and its private
# libraries only (scripts/lib/appimage-host-stack.sh). LD_LIBRARY_PATH lets
# WebKit's helper processes find the bundled WebKit; the folder change matches
# WebKit's relative helper paths. Nothing else is set.
#
# When the first argument is exactly `mcp`, exec the bundled `cutd mcp` stdio
# proxy directly and pass no other argument through.
#
# An in-app update restarts the new image with the old process's environment.
# APPDIR is always this image's folder, and LD_LIBRARY_PATH is rebuilt from
# the host's own value (kept in SHELLX_CUT_APPRUN_HOST_LD by the first
# AppRun), so nothing still points into the old image's mount. The AppImage
# runtime itself resets APPIMAGE, ARGV0 and OWD.
this_dir="$(dirname "$(readlink -f "$0")")"
case "${1-}" in
  mcp) exec "$this_dir/usr/bin/cutd" mcp ;;
esac
if [ "${SHELLX_CUT_APPRUN_HOST_LD+set}" = set ]; then
  host_ld="$SHELLX_CUT_APPRUN_HOST_LD"
else
  host_ld="${LD_LIBRARY_PATH-}"
fi
export SHELLX_CUT_APPRUN_HOST_LD="$host_ld"
export APPDIR="$this_dir"
export LD_LIBRARY_PATH="$this_dir/usr/lib${host_ld:+:$host_ld}"
cd "$this_dir/usr" || exit 1
exec "$this_dir/usr/bin/shellx-cut" "$@"
APPRUN
chmod 755 "$appdir/AppRun"

echo "[appimage] host media stack: kept $kept WebKit libraries, removed $removed"
