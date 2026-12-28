"""Measures through a simulated internet: python tools/bench_wan.py PROGRAMS NETSIM RTT_MS MBIT"""
import os, pathlib, random, shutil, subprocess, sys, tempfile, time

sys.stdout.reconfigure(encoding="utf-8")
bins, sim, rtt, mbit = pathlib.Path(sys.argv[1]), sys.argv[2], float(sys.argv[3]), float(sys.argv[4])
exe = ".exe" if os.name == "nt" else ""
port = random.randrange(20000, 40000)
REAL, SIM = f"127.0.0.1:{port}", f"127.0.0.1:{port + 1}"
tmp = pathlib.Path(tempfile.mkdtemp(prefix="brocwan"))
procs = []


def spawn(*a, wait=True):
    p = subprocess.Popen([str(x) for x in a], stdout=subprocess.PIPE if wait else subprocess.DEVNULL)
    procs.append(p)
    if wait:
        p.stdout.readline()
    return p


def broc(*a):
    t = time.perf_counter()
    r = subprocess.run([bins / f"broc{exe}", *map(str, a)], capture_output=True, text=True, encoding="utf-8")
    if r.returncode:
        sys.exit(f"broc {a}: {r.stderr}")
    return time.perf_counter() - t


def both(name, mb=0):
    ideal = mb * 8 / mbit
    up, down = broc("sync", a), broc("sync", b)
    print(f"{name:34}{up:8.2f} s{down:8.2f} s    the link alone: {ideal:5.2f} s", flush=True)


try:
    spawn(bins / f"broc-server{exe}", "--data", tmp / "srv", "--listen", REAL)
    spawn(sim, SIM, REAL, rtt, mbit)
    a, b = tmp / "a", tmp / "b"
    for d in (a, b):
        d.mkdir()
        broc("init", d, "--server", SIM, "--path", "x", "--key-file", tmp / "srv" / "key.txt")
    rnd = random.Random(5)
    print(f"RTT {rtt:g} ms, {mbit:g} Mb/s{'':14}    send  receive")
    (a / "start").write_text("x")
    broc("sync", a), broc("sync", b)
    both("no changes")
    (a / "one.txt").write_bytes(rnd.randbytes(3000))
    both("one small file")
    (a / "small").mkdir()
    for i in range(1000):
        (a / "small" / f"{i}").write_bytes(rnd.randbytes(4000))
    both("1000 files of 4 KB", 4)
    (a / "big").write_bytes(rnd.randbytes(40_000_000))
    both("a 40 MB file", 40)
    with open(a / "big", "r+b") as f:
        f.seek(20_000_000)
        f.write(b"change")
    both("a change in the 40 MB file", 1.3)
    (a / "small").rename(a / "other")
    both("a folder rename")

    for d in (a, b):
        spawn(bins / f"broc{exe}", "watch", d, wait=False)
    time.sleep(3)
    ts = []
    for i in range(6):
        (a / f"w{i}").write_bytes(rnd.randbytes(2000))
        t = time.perf_counter()
        while not (b / f"w{i}").exists():
            time.sleep(0.002)
            assert time.perf_counter() - t < 30
        ts.append(time.perf_counter() - t)
        time.sleep(0.5)
    print(f"continuous, small file A -> B: median {sorted(ts)[3] * 1000:.0f} ms")
finally:
    for p in procs:
        p.kill()
        p.wait()
    shutil.rmtree(tmp, ignore_errors=True)
