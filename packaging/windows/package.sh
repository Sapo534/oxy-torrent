#!/usr/bin/env bash
# Build a portable Windows bundle from a cross-compiled binary.
# Must run inside an MSYS2 UCRT64 shell with GTK4 and libadwaita installed.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

MINGW_PREFIX="${MINGW_PREFIX:-/ucrt64}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
NAME="oxy-torrent-${VERSION}-windows-x86_64"
EXE="target/x86_64-pc-windows-gnu/release/oxy-torrent.exe"
STAGE="dist/${NAME}"

if [[ ! -f "$EXE" ]]; then
  echo "missing $EXE; build with --target x86_64-pc-windows-gnu first" >&2
  exit 1
fi

rm -rf "$STAGE"
mkdir -p "$STAGE"

cp -f "$EXE" "$STAGE/oxy-torrent.exe"

# Copy the DLL dependency tree next to the executable.
copy_deps() {
  local target="$1"
  ldd "$target" 2>/dev/null |
    awk '{ for (i = 1; i <= NF; i++) if ($i ~ /^\/ucrt64\/bin\/.*\.dll$/) print $i }' |
    sort -u |
    while IFS= read -r dll; do
      [[ -f "$dll" ]] || continue
      local base
      base="$(basename "$dll")"
      if [[ ! -f "$STAGE/$base" ]]; then
        cp -f "$dll" "$STAGE/$base"
        copy_deps "$dll"
      fi
    done
}

copy_deps "$EXE"

# gdk-pixbuf loaders (PNG/SVG icons). Their dependencies are copied as well.
LOADERS_SRC="$MINGW_PREFIX/lib/gdk-pixbuf-2.0/2.10.0/loaders"
LOADERS_DST="$STAGE/lib/gdk-pixbuf-2.0/2.10.0/loaders"
if [[ -d "$LOADERS_SRC" ]]; then
  mkdir -p "$LOADERS_DST"
  cp -f "$LOADERS_SRC"/*.dll "$LOADERS_DST/" 2>/dev/null || true
  for loader in "$LOADERS_DST"/*.dll; do
    [[ -f "$loader" ]] && copy_deps "$loader"
  done
fi
if [[ -f "$MINGW_PREFIX/bin/gdk-pixbuf-query-loaders.exe" ]]; then
  cp -f "$MINGW_PREFIX/bin/gdk-pixbuf-query-loaders.exe" "$STAGE/"
  copy_deps "$STAGE/gdk-pixbuf-query-loaders.exe"
fi

# Runtime data expected by GTK/libadwaita.
mkdir -p "$STAGE/share"
for dir in glib-2.0 icons gtk-4.0 mime; do
  if [[ -d "$MINGW_PREFIX/share/$dir" ]]; then
    cp -r "$MINGW_PREFIX/share/$dir" "$STAGE/share/"
  fi
done

# Launcher: builds a portable loaders cache on first run and starts the app.
cat > "$STAGE/oxy-torrent.bat" <<'EOF'
@echo off
setlocal enabledelayedexpansion
cd /d "%~dp0"
set "APP_DIR=%~dp0"
set "PATH=%APP_DIR%;%PATH%"
set "XDG_DATA_DIRS=%APP_DIR%share"
set "GDK_PIXBUF_MODULEDIR=%APP_DIR%lib\gdk-pixbuf-2.0\2.10.0\loaders"
set "GDK_PIXBUF_MODULE_FILE=%APP_DIR%lib\gdk-pixbuf-2.0\2.10.0\loaders.cache"
if not exist "%GDK_PIXBUF_MODULE_FILE%" (
  if exist "%APP_DIR%gdk-pixbuf-query-loaders.exe" (
    set "LOADERS="
    for %%f in ("%GDK_PIXBUF_MODULEDIR%\*.dll") do set LOADERS=!LOADERS! "%%~ff"
    "%APP_DIR%gdk-pixbuf-query-loaders.exe" !LOADERS! > "%GDK_PIXBUF_MODULE_FILE%" 2>nul
  )
)
start "" "%APP_DIR%oxy-torrent.exe"
endlocal
EOF

cp -f README.md LICENSE "$STAGE/"
if [[ -f packaging/windows/README-WINDOWS.txt ]]; then
  cp -f packaging/windows/README-WINDOWS.txt "$STAGE/README-WINDOWS.txt"
fi

(
  cd dist
  rm -f "${NAME}.zip"
  zip -qr "${NAME}.zip" "$NAME"
)
sha256sum "dist/${NAME}.zip" > "dist/${NAME}.zip.sha256"

echo "created dist/${NAME}.zip"
