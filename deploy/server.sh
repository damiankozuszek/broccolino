#!/usr/bin/env bash
# Działa na serwerze. Zwykle uruchamia go deploy.ps1.
#   server.sh update WERSJA   zbuduj i włącz; przy niepowodzeniu wróć do poprzedniej wersji
#   server.sh rollback        wróć do poprzedniej wersji
#   server.sh test            testy na Linuksie, bez dotykania działającego serwera
#   server.sh status          stan i ostatnie komunikaty
set -euo pipefail
src=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
base=$(dirname "$src")
env_file=$base/.env

die() { echo "BŁĄD: $*" >&2; exit 1; }

command -v docker >/dev/null || die "brak Dockera. Zainstaluj: sudo apt update && sudo apt install -y docker.io docker-compose-v2"
docker=(docker)
if ! docker info >/dev/null 2>&1; then
    echo "Docker wymaga uprawnień administratora."
    docker=(sudo docker)
    "${docker[@]}" info >/dev/null || die "Docker nie działa"
fi
"${docker[@]}" compose version >/dev/null 2>&1 || die "brak Docker Compose. Zainstaluj: sudo apt install -y docker-compose-v2"

image_id() { "${docker[@]}" image inspect -f '{{.Id}}' "broccolino:$1" 2>/dev/null || true; }
compose() { "${docker[@]}" compose --project-directory "$base" --env-file "$env_file" -f "$1/deploy/compose.yaml" "${@:2}"; }

# Włącza obraz $1 z konfiguracją z katalogu $2 i czeka, aż serwer zacznie przyjmować połączenia.
start() {
    "${docker[@]}" tag "$1" broccolino:current
    compose "$2" up -d --wait --wait-timeout 300
}

# Usuwa stare obrazy tego programu; niczego innego na serwerze nie rusza.
tidy() { "${docker[@]}" image prune -f --filter label=app=broccolino >/dev/null || true; }

configure() {
    if [ -f "$env_file" ]; then
        local now
        now=$(sed -n 's/^BROC_DATA=//p' "$env_file")
        [ -z "${BROC_DATA:-}" ] || [ "$BROC_DATA" = "$now" ] ||
            die "dane są już w $now. Zmiana miejsca wymaga przeniesienia ich ręcznie (README, Serwer w Dockerze)"
        return
    fi
    local data=${BROC_DATA:-$base/data}
    [[ $data = /* ]] || die "ścieżka danych musi zaczynać się od /"
    if ! mkdir -p "$data" 2>/dev/null || [ ! -w "$data" ]; then
        # Cudzego katalogu z zawartością nie przejmujemy.
        [ -z "$(sudo ls -A "$data" 2>/dev/null)" ] || die "katalog $data nie jest pusty i należy do kogoś innego"
        sudo mkdir -p "$data"
        sudo chown "$(id -u):$(id -g)" "$data"
    fi
    chmod 700 "$data"
    cat > "$env_file" <<EOF
# Po zmianie: bash $base/src/deploy/server.sh restart
BROC_DATA=$data
BROC_USER=$(id -u):$(id -g)
# Port, albo adres i port (np. 192.168.1.10:7420), żeby słuchać tylko w jednej sieci
BROC_LISTEN=7420
# Ile dni trzymać usunięte pliki i poprzednie wersje
BROC_KEEP_DELETED=30
BROC_KEEP_VERSIONS=30
EOF
}

update() {
    configure
    echo "Buduję wersję $1. Działający serwer pracuje w tym czasie dalej."
    "${docker[@]}" build --target server --build-arg "VERSION=$1" -t broccolino:new "$src"
    local old new
    old=$(image_id current)
    new=$(image_id new)
    echo "Włączam nową wersję."
    if start "$new" "$src"; then
        [ -z "$old" ] || [ "$old" = "$new" ] || "${docker[@]}" tag "$old" broccolino:previous
        "${docker[@]}" rmi broccolino:new >/dev/null
        if [ "$src" != "$base/src" ]; then
            rm -rf "$base/src"
            cp -r "$src" "$base/src"
        fi
        tidy
        echo "Gotowe. Działa: $("${docker[@]}" exec broccolino broc-server --version)"
        return
    fi
    echo "Nowa wersja nie wstała. Jej ostatnie komunikaty:" >&2
    compose "$src" logs --tail 30 >&2 || true
    if [ -z "$old" ]; then
        compose "$src" down || true
        die "instalacja nieudana"
    fi
    if start "$old" "$base/src"; then
        die "aktualizacja nieudana; działa poprzednia wersja"
    fi
    die "aktualizacja nieudana, a poprzednia wersja też nie wstała. Dane są w $(sed -n 's/^BROC_DATA=//p' "$env_file")"
}

rollback() {
    local old now
    old=$(image_id previous)
    now=$(image_id current)
    [ -n "$old" ] || die "nie ma poprzedniej wersji"
    if start "$old" "$src"; then
        "${docker[@]}" tag "$now" broccolino:previous
        echo "Przywrócono: $("${docker[@]}" exec broccolino broc-server --version)"
        return
    fi
    compose "$src" logs --tail 30 >&2 || true
    start "$now" "$src" || die "żadna wersja nie wstała"
    die "poprzednia wersja nie wstała; nadal działa obecna"
}

case ${1:-} in
    update) update "${2:-nieznana}" ;;
    rollback) rollback ;;
    restart) compose "$src" up -d --wait --wait-timeout 300 ;;
    test)
        "${docker[@]}" build --target test -t broccolino-test "$src"
        "${docker[@]}" run --rm broccolino-test
        ;;
    status) compose "$src" ps; compose "$src" logs --tail 30 ;;
    *) die "użycie: server.sh update WERSJA | rollback | restart | test | status" ;;
esac
