#!/usr/bin/env bash
# Tries the image with the real compose.yaml: smoke.sh IMAGE
set -euo pipefail
dir=$(mktemp -d) repo=$PWD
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
# A backup server gets everything, and then takes the place of the main one.
mkdir -p "$dir/backup/data" "$dir/out"
sed "s|image: .*|image: $1|; s|container_name: .*|container_name: broccolino-backup|; s|192.168.1.10|$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.Gateway}}{{end}}' broccolino)|" "$repo/compose.backup.yaml" > backup/compose.yaml
docker compose exec -T broccolino cat /data/key.txt > backup/data/key.txt
backup() { docker compose -p backup -f backup/compose.yaml "$@"; }
trap 'docker compose logs; backup logs; backup down; docker compose down' EXIT
backup up -d --wait --wait-timeout 60
for i in $(seq 60); do backup logs | grep -q "up to date" && break; sleep 1; done
backup logs | grep "up to date"
docker compose exec -T broccolino sh -c 'echo later > /tmp/b/later'
sync b
sleep 3
# A downloaded program works in this container too, and is used after a restart.
backup exec -T broccolino sh -c 'mkdir -p /data/program && cp /usr/local/bin/broc-server /data/program/broc-server-99.0.0'
backup up -d --force-recreate --wait --wait-timeout 60
sleep 3
backup exec -T broccolino sh -c 'readlink /proc/[0-9]*/exe | grep -qx /data/program/broc-server-99.0.0'
backup down
backup run -d --rm --name broccolino-taken broccolino --listen 0.0.0.0:7420
sleep 3
docker exec broccolino-taken sh -c 'mkdir /tmp/c && broc init /tmp/c --server 127.0.0.1:7420 --path x --key-file /data/key.txt --device c && broc sync /tmp/c && grep -qx later /tmp/c/later && grep -qx content /tmp/c/file'
docker stop broccolino-taken
echo "The image works: $(docker compose exec -T broccolino broc-server --version)"
