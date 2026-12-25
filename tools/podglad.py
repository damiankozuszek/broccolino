"""Podgląd na tym komputerze: próbny serwer z panelem i przykładowymi plikami.

Użycie: python tools/podglad.py [--od-nowa]

Zmiany w src/server/panel widać po odświeżeniu strony, a po zmianie plików .rs skrypt sam
buduje i uruchamia program od nowa. Dane leżą w ~/broccolino-podglad i nie mają nic wspólnego
z prawdziwym serwerem. `--od-nowa` kasuje je i tworzy przykłady jeszcze raz.
"""
import atexit, ctypes, json, os, pathlib, random, shutil, socket, subprocess, sys, time, urllib.request

sys.stdout.reconfigure(encoding="utf-8", line_buffering=True)
ROOT = pathlib.Path(__file__).resolve().parent.parent
HOME = pathlib.Path.home() / "broccolino-podglad"
MARK = HOME / "to-jest-podglad"
SYNC, WEB = "127.0.0.1:7430", "127.0.0.1:7431"
PASSWORD = "podglad-lokalny"  # tylko dla tego próbnego serwera, dostępnego wyłącznie z tego komputera
EXE = ".exe" if os.name == "nt" else ""
running = []


def die_together():
    """Windows: zamknięcie skryptu w dowolny sposób zamyka też serwer i klientów."""
    if os.name != "nt":
        return
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    k.CreateJobObjectW.restype = k.GetCurrentProcess.restype = ctypes.c_void_p
    job = ctypes.c_void_p(k.CreateJobObjectW(None, None))
    info = (ctypes.c_byte * 144)()  # JOBOBJECT_EXTENDED_LIMIT_INFORMATION
    ctypes.c_uint32.from_buffer(info, 16).value = 0x2000  # KILL_ON_JOB_CLOSE
    k.SetInformationJobObject(job, 9, info, len(info))
    if not k.AssignProcessToJobObject(job, ctypes.c_void_p(k.GetCurrentProcess())):
        print("uwaga: po zamknięciu skryptu serwer podglądu może zostać uruchomiony")


def stop():
    while running:
        p = running.pop()
        p.kill()
        p.wait()


def start(*a, **env):
    p = subprocess.Popen([str(x) for x in a], env={**os.environ, **env}, stdout=subprocess.DEVNULL)
    running.append(p)
    return p


def broc(*a):
    subprocess.run([str(HOME / "bin" / f"broc{EXE}"), *map(str, a)], check=True, stdout=subprocess.DEVNULL)


def build():
    r = subprocess.run(["cargo", "build", "--locked", "--bins", "--message-format=json-render-diagnostics"], cwd=ROOT, stdout=subprocess.PIPE, text=True, encoding="utf-8")
    if r.returncode:
        return False
    stop()  # działającego programu Windows nie pozwoli podmienić
    (HOME / "bin").mkdir(parents=True, exist_ok=True)
    for line in r.stdout.splitlines():
        exe = json.loads(line).get("executable")
        if exe:
            shutil.copy2(exe, HOME / "bin")
    return True


def write(root, files):
    rnd = random.Random(7)
    for name, content in files.items():
        p = root / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(rnd.randbytes(content) if isinstance(content, int) else content.encode())


def examples():
    """Pliki, wersje, kosz i konflikt, żeby każdy widok panelu miał co pokazać."""
    pc, laptop = HOME / "komputer", HOME / "laptop"
    for d, at in [(pc, "/"), (laptop, "Dom")]:
        d.mkdir()
        broc("init", d, "--server", SYNC, "--path", at, "--key-file", HOME / "serwer" / "key.txt", "--device", d.name)
    write(pc, {
        "lista zakupów.txt": "brokuły\n",
        "Dom/raport.docx": 40_000,
        "Dom/Faktury/2025/prąd.pdf": 90_000,
        "Dom/Faktury/2026/woda.pdf": 120_000,
        "Dom/Umowy/najem mieszkania z bardzo długą nazwą, żeby sprawdzić zawijanie w panelu.pdf": 300_000,
        "Dom/stare/notatki.txt": "do kosza",
        "Praca/Most #7/Rysunki/przekrój A-A.dwg": 2_500_000,
        "Praca/Most #7/opis.txt": "opis",
        "Zdjęcia/Wakacje/film.mp4": 25_000_000,
        **{f"Zdjęcia/Wakacje/IMG_{i:04}.jpg": 3_000 for i in range(1, 701)},
    })
    (pc / "Pusty folder").mkdir()
    broc("sync", pc)
    broc("sync", laptop)
    write(pc, {"Dom/raport.docx": 41_000})
    broc("sync", pc)
    write(laptop, {"raport.docx": 42_000})  # laptop nie zna jeszcze poprzedniej zmiany
    broc("sync", laptop)
    shutil.rmtree(pc / "Dom" / "stare")
    (pc / "Praca/Most #7/opis.txt").rename(pc / "Praca/opis mostu.txt")
    broc("sync", pc)


def run():
    bins = HOME / "bin"
    server = start(bins / f"broc-server{EXE}", "--data", HOME / "serwer", "--listen", SYNC, "--web", WEB, BROC_PANEL=str(ROOT / "src/server/panel"))
    for _ in range(100):
        try:
            urllib.request.urlopen(f"http://{WEB}/api/state", timeout=1).close()
            break
        except OSError:
            if server.poll() is not None:
                sys.exit("serwer podglądu się nie uruchomił")
            time.sleep(0.1)
    key = (HOME / "serwer" / "key.txt").read_text().strip()
    body = json.dumps({"key": key, "password": PASSWORD}).encode()
    urllib.request.urlopen(urllib.request.Request(f"http://{WEB}/api/setup", body, {"X-Broccolino": "1"})).close()
    if not (HOME / "gotowe").exists():
        print("tworzę przykładowe pliki…")
        examples()
        (HOME / "gotowe").touch()
    for d in ("komputer", "laptop"):
        start(bins / f"broc{EXE}", "watch", HOME / d)
    print(f"\nPanel:  http://{WEB}   hasło: {PASSWORD}\nPliki:  {HOME / 'komputer'}  (zmiany trafiają na próbny serwer)\nKoniec: Ctrl+C\n")


def sources():
    files = [*(ROOT / "src").rglob("*.rs"), ROOT / "Cargo.toml", ROOT / "Cargo.lock"]
    return {str(p): p.stat().st_mtime_ns for p in files if p.exists()}


def main():
    if HOME.exists() and any(HOME.iterdir()) and not MARK.exists():
        sys.exit(f"{HOME} istnieje i nie jest folderem podglądu; nic nie ruszam")
    with socket.socket() as probe:
        if probe.connect_ex(("127.0.0.1", int(WEB.split(":")[1]))) == 0:
            sys.exit(f"podgląd już działa: http://{WEB}")
    die_together()
    atexit.register(stop)
    if "--od-nowa" in sys.argv and HOME.exists():
        shutil.rmtree(HOME)
    HOME.mkdir(exist_ok=True)
    MARK.touch()
    seen = sources()
    print("buduję…")
    if not build():
        sys.exit(1)
    if not (HOME / "gotowe").exists():  # przerwane tworzenie przykładów
        for d in ("serwer", "komputer", "laptop"):
            shutil.rmtree(HOME / d, ignore_errors=True)
    run()
    while True:
        time.sleep(1)
        now = sources()
        if now != seen:
            seen = now
            print("zmiana w kodzie, buduję…")
            if build():
                run()
            else:
                print("nie zbudowało się; działa nadal poprzednia wersja")


try:
    main()
except KeyboardInterrupt:
    pass
