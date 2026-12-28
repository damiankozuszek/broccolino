"""Measures the speed of the real programs, with the server and two clients on the same machine.

Usage: python tools/bench.py FOLDER_WITH_PROGRAMS [size_of_the_big_file_MB]
The data goes to a temporary folder and is removed afterwards.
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
    extra = f"{mb / t:8.0f} MB/s" if mb else f"{files / t:8.0f} files/s" if files else ""
    print(f"{name:44}{t:8.2f} s {extra}", flush=True)


def same(a, b):
    names = lambda r: sorted(p.relative_to(r) for p in r.rglob("*") if p.is_file() and ".broccolino" not in p.parts)
    n = names(a)
    assert n == names(b), "different lists of files"
    assert all(filecmp.cmp(a / x, b / x, shallow=False) for x in n), "different content"


tmp = pathlib.Path(tempfile.mkdtemp(prefix="brocbench"))
srv = server(tmp)
try:
    a, b = tmp / "a", tmp / "b"
    for d in (a, b):
        d.mkdir()
        broc("init", d, "--server", ADDR, "--path", "bench", "--key-file", tmp / "srv" / "key.txt")
    rnd = random.Random(1)

    n = 10000
    for i in range(n):
        p = a / "small" / str(i // 200)
        p.mkdir(parents=True, exist_ok=True)
        (p / f"{i}.dat").write_bytes(rnd.randbytes(rnd.randint(500, 20000)))
    t = time.perf_counter()
    shutil.copytree(a / "small", tmp / "copy")
    row("10,000 small files: plain local copy", time.perf_counter() - t, files=n)
    row("10,000 small files: upload", broc("sync", a)[0], files=n)
    row("10,000 small files: download", broc("sync", b)[0], files=n)
    row("nothing changed", min(broc("sync", a)[0] for _ in range(3)))

    big = a / "big.bin"
    with open(big, "wb") as f:
        for _ in range(big_mb // 16):
            f.write(rnd.randbytes(16 << 20))
    row(f"{big_mb} MB in one file: upload", broc("sync", a)[0], mb=big_mb)
    row(f"{big_mb} MB in one file: download", broc("sync", b)[0], mb=big_mb)

    with open(big, "r+b") as f:
        f.seek(big_mb << 19)
        f.write(b"change in middle")
    t, out = broc("sync", a)
    row("change of 15 bytes in the big one: upload", t)
    print("   ", out)
    row("change of 15 bytes in the big one: download", broc("sync", b)[0])

    (a / "small").rename(a / "moved")
    t, out = broc("sync", a)
    row("rename of a folder with 10,000 files: send", t)
    print("   ", out)
    row("rename of a folder with 10,000 files: receive", broc("sync", b)[0])
    row("rename of a %d MB file: send" % big_mb, (big.rename(a / "other.bin"), broc("sync", a)[0])[1])
    row("rename of a %d MB file: receive" % big_mb, broc("sync", b)[0])

    (a / "flat").mkdir()
    for i in range(3000):
        (a / "flat" / f"{i}.dat").write_bytes(rnd.randbytes(5000))
    row("3,000 files in one folder: upload", broc("sync", a)[0], files=3000)
    row("3,000 files in one folder: download", broc("sync", b)[0], files=3000)
    (a / "flat").rename(a / "flat2")
    broc("sync", a)
    row("rename of that folder: receive", broc("sync", b)[0])
    same(a, b)

    # Kills the client and the server during the transfer, and then finishes normally.
    (a / "new").mkdir()
    for i in range(300):
        (a / "new" / f"{i}.dat").write_bytes(rnd.randbytes(3000))
    with open(a / "new" / "second.bin", "wb") as f:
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
    print("Processes killed during the transfer: identical data on both sides")
finally:
    srv.kill()
    srv.wait()
    shutil.rmtree(tmp, ignore_errors=True)
