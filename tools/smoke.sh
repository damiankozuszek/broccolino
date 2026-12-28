#!/usr/bin/env bash
# Tries the image with the real compose.yaml: smoke.sh IMAGE
set -euo pipefail
dir=$(mktemp -d)
sed "s|image: .*|image: $1|" compose.yaml > "$dir/compose.yaml"
cd "$dir"
trap 'docker compose logs; docker compose down' EXIT
docker compose up -d --wait --wait-timeout 60
sync() { docker compose exec -T broccolino broc sync "/tmp/$1"; }
folder() { docker compose exec -T broccolino broc init "/tmp/$1" --server 127.0.0.1:7420 --path x --key-file /data/key.txt --device "$1"; }
docker compose exec -T broccolino sh -c 'mkdir /tmp/a && echo content > /tmp/a/file'
folder a && sync a
# A new container on the same data, as in an update.
docker compose up -d --force-recreate --wait --wait-timeout 60
docker compose exec -T broccolino mkdir /tmp/b
folder b && sync b
docker compose exec -T broccolino grep -qx content /tmp/b/file
docker compose exec -T broccolino bash -c 'exec 3<>/dev/tcp/127.0.0.1/7421; printf "GET /api/state HTTP/1.0\r\n\r\n" >&3; grep -q "\"setup\":true" <&3'
echo "The image works: $(docker compose exec -T broccolino broc-server --version)"
