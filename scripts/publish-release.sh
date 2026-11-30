#!/bin/zsh
# Puts a built release where people get it: the installers on the website's download store and the
# update feeds that installed apps read. Run it after the files of a version are in dist/<version>
# (see docs/development.md). The token of the store is read from BLOB_READ_WRITE_TOKEN, or from the
# website's .env, and is never printed.
#
#   scripts/publish-release.sh 0.3.1
#
# SDTERM_SITE is the website's folder (default: ../sem-devs-website next to this repository).
set -e
VERSION=${1:?usage: scripts/publish-release.sh <version>}
cd "$(dirname "$0")/.."
ROOT=$PWD
SITE=${SDTERM_SITE:-$ROOT/../sem-devs-website}
DIST=$ROOT/dist/$VERSION
STORE=55xxovadfasfy2ql

[ -d "$DIST" ] || { echo "There is no $DIST: build the release first."; exit 1; }
[ -f "$DIST/latest-mac.json" ] && [ -f "$DIST/latest-win.json" ] && [ -f "$DIST/latest-linux.json" ] \
  || { echo "$DIST is missing a feed (latest-mac, latest-win or latest-linux)."; exit 1; }
grep -q "\"version\":\"$VERSION\"" "$DIST/latest-mac.json" || { echo "latest-mac.json is not for $VERSION."; exit 1; }

TOKEN=${BLOB_READ_WRITE_TOKEN:-$(grep -h '^BLOB_READ_WRITE_TOKEN=' "$SITE/.env" 2>/dev/null | head -1 | cut -d= -f2- | tr -d "\"'\r")}
[ -n "$TOKEN" ] || { echo "No BLOB_READ_WRITE_TOKEN in the environment or in $SITE/.env."; exit 1; }
# The store is named inside the token: a token of another store would put the files where the apps
# do not look.
[ "$(printf '%s' "$TOKEN" | cut -d_ -f4 | tr 'A-Z' 'a-z')" = "$STORE" ] \
  || { echo "That token is for another store than the updates'. Nothing was uploaded."; exit 1; }
hide() { sed "s/$TOKEN/[token]/g"; }

echo "1/3  installers to the website's store"
(cd "$SITE" && BLOB_READ_WRITE_TOKEN="$TOKEN" node scripts/upload-sdterm-downloads.mjs "$DIST" 2>&1 | hide | tail -15)

echo "2/3  do the files online match the ones here?"
URL=https://$STORE.public.blob.vercel-storage.com/sdterm/native-downloads
bad=0
for pair in "sdterm-native-macOS-Apple-Silicon.dmg:sdterm-native-$VERSION-mac-arm64.dmg" \
            "sdterm-native-Windows-x64-Setup.exe:sdterm-native-$VERSION-win-x64-setup.exe" \
            "sdterm-native-Linux-x86_64.AppImage:sdterm-native-$VERSION-linux-x86_64.AppImage"; do
  online=$(curl -sI "$URL/${pair%%:*}" | tr -d '\r' | awk 'tolower($1)=="content-length:"{print $2}')
  here=$(stat -f%z "$DIST/${pair##*:}")
  if [ "$online" = "$here" ]; then echo "  OK    ${pair%%:*} ($here bytes)"; else echo "  DIFF  ${pair%%:*} online=$online here=$here"; bad=1; fi
done
[ $bad = 0 ] || { echo "The files online are not the new ones. The update feeds were NOT published."; exit 1; }

echo "3/3  update feeds, so installed apps see $VERSION"
[ -d "$ROOT/scripts/node_modules" ] || (cd "$ROOT/scripts" && npm install --no-audit --no-fund 2>&1 | tail -1)
BLOB_READ_WRITE_TOKEN="$TOKEN" node "$ROOT/scripts/publish-update.mjs" "$DIST" 2>&1 | hide | tail -10

for f in latest-mac latest-win latest-linux; do
  printf '  %s: ' "$f"
  curl -s "https://$STORE.public.blob.vercel-storage.com/sdterm/native-updates/$f.json?x=$(date +%s)" \
    | python3 -c "import sys,json; print(json.load(sys.stdin)['version'])"
done
echo "Done. The website's page still has to say $VERSION (lib/sdterm-downloads.ts)."
