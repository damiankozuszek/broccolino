#!/usr/bin/env bash
# Próba obrazu z prawdziwym compose.yaml: smoke.sh OBRAZ
set -euo pipefail
dir=$(mktemp -d)
sed "s|image: .*|image: $1|" compose.yaml > "$dir/compose.yaml"
cd "$dir"
trap 'docker compose logs; docker compose down' EXIT
docker compose up -d --wait --wait-timeout 60
sync() { docker compose exec -T broccolino broc sync "/tmp/$1"; }
folder() { docker compose exec -T broccolino broc init "/tmp/$1" --server 127.0.0.1:7420 --library x --key-file /data/key.txt --device "$1"; }
docker compose exec -T broccolino sh -c 'mkdir /tmp/a && echo treść > /tmp/a/plik'
folder a && sync a
# Nowy kontener na tych samych danych, jak przy aktualizacji.
docker compose up -d --force-recreate --wait --wait-timeout 60
docker compose exec -T broccolino mkdir /tmp/b
folder b && sync b
docker compose exec -T broccolino grep -qx treść /tmp/b/plik
docker compose exec -T broccolino bash -c 'exec 3<>/dev/tcp/127.0.0.1/7421; printf "GET /api/state HTTP/1.0\r\n\r\n" >&3; grep -q "\"configured\":false" <&3'
echo "Obraz działa: $(docker compose exec -T broccolino broc-server --version)"
