# Instaluje i aktualizuje serwer Broccolino na Ubuntu przez SSH.
#   deploy.ps1 uzytkownik@serwer                  instalacja lub aktualizacja
#   deploy.ps1 uzytkownik@serwer -Data /mnt/dysk/broccolino   pierwsza instalacja, dane w innym miejscu
#   deploy.ps1 uzytkownik@serwer -Rollback | -Test | -Status
param(
    [Parameter(Mandatory)][ValidatePattern('^[A-Za-z0-9_][A-Za-z0-9_.@-]*$')][string]$Target,
    [int]$Port = 22,
    [ValidatePattern('^/[A-Za-z0-9_./-]+$')][string]$Data,
    [string]$KeyFile = (Join-Path $HOME 'broccolino-key.txt'),
    [switch]$Rollback, [switch]$Test, [switch]$Status
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
function Assert-Exit($what) { if ($LASTEXITCODE -ne 0) { Write-Host "BŁĄD: $what" -ForegroundColor Red; exit 1 } }

if ($Rollback -or $Status) {
    $cmd = if ($Rollback) { 'rollback' } else { 'status' }
    ssh -t -p $Port $Target "bash broccolino/src/deploy/server.sh $cmd"
    Assert-Exit $cmd
    exit 0
}

$version = git -C $root describe --always --tags
Assert-Exit 'git describe'
if (git -C $root status --porcelain) {
    Write-Host 'Uwaga: są niezapisane zmiany. Wysyłam ostatni commit, bez nich.' -ForegroundColor Yellow
}
$tar = Join-Path $env:TEMP 'broccolino-src.tar.gz'
git -C $root archive --format=tar.gz -o $tar HEAD
Assert-Exit 'git archive'

Write-Host "Wysyłam wersję $version na $Target"
scp -q -P $Port $tar "${Target}:broccolino-src.tar.gz"
Assert-Exit 'wysyłanie'
Remove-Item $tar

$dir = if ($Test) { 'broccolino/src.test' } else { 'broccolino/src.new' }
$cmd = if ($Test) { 'test' } else { "update $version" }
$set = if ($Data) { "BROC_DATA=$Data " } else { '' }
ssh -t -p $Port $Target ("rm -rf $dir && mkdir -p $dir && tar -xzf broccolino-src.tar.gz -C $dir && " +
    "rm broccolino-src.tar.gz && ${set}bash $dir/deploy/server.sh $cmd")
Assert-Exit 'polecenie na serwerze nie powiodło się'
if ($Test) { exit 0 }

if (-not (Test-Path $KeyFile)) {
    # .env zna miejsce danych, także gdy nie jest domyślne.
    $where = ssh -p $Port $Target "sed -n 's/^BROC_DATA=//p' broccolino/.env"
    Assert-Exit 'odczyt miejsca danych'
    scp -q -P $Port "${Target}:$where/key.txt" $KeyFile
    Assert-Exit 'pobranie klucza'
    Write-Host "Klucz dostępu zapisany w $KeyFile. Kto go ma, ten ma dostęp do wszystkich plików."
}
$server = ($Target -split '@')[-1]
Write-Host 'Podłączenie folderu:'
Write-Host "  broc init C:\Pliki --server ${server}:7420 --library dom --key-file `"$KeyFile`""
