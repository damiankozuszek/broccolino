#!/usr/bin/env bash
# Tries the desktop program on Linux or macOS with a server beside it: smoke-desktop.sh FOLDER_WITH_PROGRAMS PICTURES
# Uses the settings of the user, so it is meant for a build machine.
set -euo pipefail
bin=$(cd "$1" && pwd) shots=$2 dir=$(cd "$(mktemp -d)" && pwd -P)
mkdir -p "$shots"
"$bin/broc-server" --data "$dir/srv" --listen 127.0.0.1:7520 --web 127.0.0.1:7521 & server=$!
trap '"$bin/broc-tray" --stop || true; kill $server' EXIT
wait_for() { for _ in $(seq 100); do if eval "$1"; then return; fi; sleep .1; done; echo "failed: $1"; exit 1; }
shot() { sleep 2; if [ "$(uname)" = Darwin ]; then screencapture -x "$shots/$1.png" || true; else import -window root "$shots/$1.png"; fi; }
wait_for "[ -s '$dir/srv/key.txt' ]"

# Without a folder: the window for connecting, in both languages.
for lang in en pl; do
  BROCCOLINO_LANG=$lang "$bin/broc-tray" & tray=$!
  shot "setup-$lang"
  kill -0 $tray
  "$bin/broc-tray" --stop
  wait $tray
done

mkdir "$dir/a" "$dir/b"
echo one > "$dir/a/file.txt"
"$bin/broc" init "$dir/a" --server 127.0.0.1:7520 --key-file "$dir/srv/key.txt" --device first
"$bin/broc" init "$dir/b" --server 127.0.0.1:7520 --key-file "$dir/srv/key.txt" --device second
"$bin/broc" autostart "$dir/a"
wait_for "'$bin/broc' sync '$dir/b' > /dev/null && [ -f '$dir/b/file.txt' ]"
echo two > "$dir/b/new.txt"
"$bin/broc" sync "$dir/b"
wait_for "[ -f '$dir/a/new.txt' ]"
"$bin/broc-tray" # started again: shows its window
shot panel
"$bin/broc-tray" --window versions "$dir/a/file.txt"
shot versions
"$bin/broc" autostart
"$bin/broc" autostart "$dir/a" --off
"$bin/broc-tray" --stop
echo "The desktop program works"
