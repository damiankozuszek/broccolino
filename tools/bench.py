"""Pomiar wydajności na prawdziwych binariach, serwer i dwa klienty na tej samej maszynie.

Użycie: python tools/bench.py KATALOG_Z_BINARIAMI [rozmiar_dużego_pliku_MB]
Dane trafiają do katalogu tymczasowego i są po pomiarze usuwane.
"""
import filecmp, os, pathlib, random, shutil, subprocess, sys, tempfile, time

sys.stdout.reconfigure(encoding="utf-8")
bins = pathlib.Path(sys.argv[1])
big_mb = int(sys.argv[2]) if len(sys.argv) > 2 else 1024
exe = ".exe" if os.name == "nt" else ""
ADDR = "127.0.0.1:7499"


def server(d):
    p = subprocess.Popen([bins / f"broc-server{exe}", "--data", d / "srv", "--listen", ADDR], stdout=subprocess.PIPE)
    p.stdout.readline()
    return p


def broc(*a):
    t = time.perf_counter()
    r = subprocess.run([bins / f"broc{exe}", *map(str, a)], capture_output=True, text=True, encoding="utf-8")
    if r.returncode:
        sys.exit(f"broc {a}: {r.stderr}")
    return time.perf_counter() - t, r.stdout.strip().splitlines()[0]


def row(name, t, mb=None, files=None):
    extra = f"{mb / t:8.0f} MB/s" if mb else f"{files / t:8.0f} plików/s" if files else ""
    print(f"{name:44}{t:8.2f} s {extra}", flush=True)


def same(a, b):
    names = lambda r: sorted(p.relative_to(r) for p in r.rglob("*") if p.is_file() and ".broccolino" not in p.parts)
    n = names(a)
    assert n == names(b), "różne listy plików"
    assert all(filecmp.cmp(a / x, b / x, shallow=False) for x in n), "różna treść"


tmp = pathlib.Path(tempfile.mkdtemp(prefix="brocbench"))
srv = server(tmp)
try:
    a, b = tmp / "a", tmp / "b"
    for d in (a, b):
        d.mkdir()
        broc("init", d, "--server", ADDR, "--library", "bench", "--key-file", tmp / "srv" / "key.txt")
    rnd = random.Random(1)

    n = 10000
    for i in range(n):
        p = a / "male" / str(i // 200)
        p.mkdir(parents=True, exist_ok=True)
        (p / f"{i}.dat").write_bytes(rnd.randbytes(rnd.randint(500, 20000)))
    t = time.perf_counter()
    shutil.copytree(a / "male", tmp / "kopia")
    row("10 000 małych: zwykła kopia lokalna", time.perf_counter() - t, files=n)
    row("10 000 małych: wysyłanie", broc("sync", a)[0], files=n)
    row("10 000 małych: pobieranie", broc("sync", b)[0], files=n)
    row("nic się nie zmieniło", min(broc("sync", a)[0] for _ in range(3)))

    big = a / "duzy.bin"
    with open(big, "wb") as f:
        for _ in range(big_mb // 16):
            f.write(rnd.randbytes(16 << 20))
    row(f"{big_mb} MB w jednym pliku: wysyłanie", broc("sync", a)[0], mb=big_mb)
    row(f"{big_mb} MB w jednym pliku: pobieranie", broc("sync", b)[0], mb=big_mb)

    with open(big, "r+b") as f:
        f.seek(big_mb << 19)
        f.write(b"zmiana w srodku")
    t, out = broc("sync", a)
    row("zmiana 15 bajtów w dużym: wysyłanie", t)
    print("   ", out)
    row("zmiana 15 bajtów w dużym: pobieranie", broc("sync", b)[0])

    (a / "male").rename(a / "przeniesione")
    t, out = broc("sync", a)
    row("zmiana nazwy folderu z 10 000 plików: wysłanie", t)
    print("   ", out)
    row("zmiana nazwy folderu z 10 000 plików: odbiór", broc("sync", b)[0])
    row("zmiana nazwy pliku %d MB: wysłanie" % big_mb, (big.rename(a / "inny.bin"), broc("sync", a)[0])[1])
    row("zmiana nazwy pliku %d MB: odbiór" % big_mb, broc("sync", b)[0])

    (a / "plaski").mkdir()
    for i in range(3000):
        (a / "plaski" / f"{i}.dat").write_bytes(rnd.randbytes(5000))
    row("3 000 plików w jednym folderze: wysyłanie", broc("sync", a)[0], files=3000)
    row("3 000 plików w jednym folderze: pobieranie", broc("sync", b)[0], files=3000)
    (a / "plaski").rename(a / "plaski2")
    broc("sync", a)
    row("zmiana nazwy tego folderu: odbiór", broc("sync", b)[0])
    same(a, b)

    # Zabijamy klienta i serwer w trakcie transferu, potem kończymy normalnie.
    (a / "nowy").mkdir()
    for i in range(300):
        (a / "nowy" / f"{i}.dat").write_bytes(rnd.randbytes(3000))
    with open(a / "nowy" / "drugi.bin", "wb") as f:
        for _ in range(16):
            f.write(rnd.randbytes(16 << 20))
    for side in (a, b):
        for delay in (0.15, 0.3):
            p = subprocess.Popen([bins / f"broc{exe}", "sync", side], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            time.sleep(delay)
            srv.kill(); srv.wait()
            p.kill(); p.wait()
            srv = server(tmp)
        broc("sync", side)
    same(a, b)
    print("Zabicie procesów w trakcie transferu: dane po obu stronach identyczne")
finally:
    srv.kill()
    srv.wait()
    shutil.rmtree(tmp, ignore_errors=True)
