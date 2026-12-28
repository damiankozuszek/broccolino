#!/usr/bin/env bash
# Tries updating an installed program: smoke-update.sh INSTALLER PROGRAM. A page beside pretends that this installer is a
# much newer version, so in the end the program says that the version is not the one it wanted.
# Uses the settings of the user, so it is meant for a build machine.
set -euo pipefail
file=$1 tray=$2 dir=$(mktemp -d)
python=python3; python3 --version > /dev/null 2>&1 || python=python # Windows may have only an advertisement of the shop
name=$(basename "$file" | sed -E 's/[0-9]+\.[0-9]+\.[0-9]+/99.0.0/')
mkdir "$dir/web"; cp "$file" "$dir/web/$name"
sum=$("$python" -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$dir/web/$name")
release() { echo "{\"tag_name\":\"v99.0.0\",\"assets\":[{\"name\":\"$name\",\"size\":$(wc -c < "$dir/web/$name"),\"digest\":\"sha256:$1\",\"browser_download_url\":\"http://127.0.0.1:7599/$name\"}]}" > "$dir/web/latest"; }
"$python" -m http.server 7599 --bind 127.0.0.1 --directory "$dir/web" > /dev/null 2>&1 & web=$!
trap 'kill $web' EXIT
export BROCCOLINO_UPDATES=http://127.0.0.1:7599/latest
temp=$("$python" -c 'import tempfile; print(tempfile.gettempdir())')
left() { ls -d "$temp"/broccolino-update-* 2> /dev/null; }
pids() { if [ "${OS:-}" = Windows_NT ]; then tasklist //FI "IMAGENAME eq broc-tray.exe" //NH | awk '/broc-tray/{print $2}'; else pgrep -x broc-tray || true; fi; }
stamp() { "$python" -c 'import os,sys; s=os.stat(sys.argv[1]); print(s.st_ino, s.st_ctime_ns)' "$tray"; }
if [ -z "$(pids)" ]; then "$tray" > /dev/null 2>&1 & sleep 4; fi
before=$(pids) was=$(stamp)
[ -n "$before" ]
release 0000
if "$tray" --update; then echo "a damaged file was accepted"; exit 1; fi
if left; then echo "the damaged file stayed"; exit 1; fi
[ "$(pids)" = "$before" ]
release "$sum"
"$tray" --update
for i in $(seq 120); do now=$(pids); if [ -n "$now" ] && [ "$now" != "$before" ] && ! left; then break; fi; sleep 1; done
echo "before: $before ($was), after: $now ($(stamp))"
[ -n "$now" ] && [ "$now" != "$before" ] && [ "$(stamp)" != "$was" ]
if left; then echo "the downloaded files stayed"; exit 1; fi
"$tray" --version
if [ -z "${KEEP:-}" ]; then "$tray" --stop; fi
echo "The update works"
