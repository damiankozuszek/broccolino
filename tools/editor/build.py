"""Builds src/server/panel/editor.js.gz and packs the libraries for viewing documents (panel/lib). Needs only Python: python tools/editor/build.py

Downloads to a temporary folder exactly the npm packages listed in packages.txt and checks their hashes.
With --update it chooses the newest versions by itself and writes a new list."""
import base64, gzip, hashlib, io, json, os, platform, subprocess, sys, tarfile, tempfile, urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
PANEL = HERE.parents[1] / "src/server/panel"
WANT = ["@codemirror/" + x for x in "autocomplete commands lang-markdown language language-data search state view".split()] + ["@lezer/highlight", "markdown-it"]
# These go to the panel unchanged, only compressed; their dependencies are already inside.
READY = {
    "pdfjs-dist": ["legacy/build/pdf.min.mjs>pdf.mjs", "legacy/build/pdf.worker.min.mjs>pdf.worker.mjs", "wasm/openjpeg_nowasm_fallback.js", "wasm/jbig2_nowasm_fallback.js", "standard_fonts/*.pfb", "standard_fonts/*.ttf"],
    "docx-preview": ["dist/docx-preview.min.js>docx-preview.js"],
    "jszip": ["dist/jszip.min.js>jszip.js"],
}
TOOL = {"Windows": "win32", "Linux": "linux", "Darwin": "darwin"}[platform.system()] + ("-arm64" if platform.machine().lower() in ("arm64", "aarch64") else "-x64")


def get(url):
    return urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "npm-fetch"}), timeout=60).read()


def about(name, version):
    return json.loads(get(f"https://registry.npmjs.org/{name.replace('/', '%2f')}/{version}"))


def newest():
    todo, out = WANT[:], {}
    while todo:
        n = todo.pop()
        if n not in out:
            m = about(n, "latest")
            out[n] = (m["version"], m["dist"]["integrity"])
            todo += m.get("dependencies", {})
    for n in READY:
        m = about(n, "latest")
        out[n] = (m["version"], m["dist"]["integrity"])
    e = about("esbuild", "latest")["version"]
    for t in ("win32-x64", "linux-x64", "linux-arm64", "darwin-arm64"):
        out["@esbuild/" + t] = (e, about("@esbuild/" + t, e)["dist"]["integrity"])
    (HERE / "packages.txt").write_text("".join(f"{n} {v} {i}\n" for n, (v, i) in sorted(out.items())), "utf-8", newline="\n")


def unpack(name, version, integrity, to):
    data = get(f"https://registry.npmjs.org/{name}/-/{name.split('/')[-1]}-{version}.tgz")
    alg, want = integrity.split("-", 1)
    if base64.b64encode(hashlib.new(alg, data).digest()).decode() != want:
        sys.exit(f"wrong hash of the package {name}")
    with tarfile.open(fileobj=io.BytesIO(data)) as t:
        for m in t.getmembers():
            rel = Path(*m.name.split("/")[1:])
            if m.isfile() and ".." not in rel.parts:
                p = to / "node_modules" / name / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_bytes(t.extractfile(m).read())


if "--update" in sys.argv:
    newest()
with tempfile.TemporaryDirectory() as d:
    d = Path(d)
    for line in (HERE / "packages.txt").read_text("utf-8").split("\n"):
        if line and (not line.startswith("@esbuild/") or line.startswith(f"@esbuild/{TOOL} ")):
            unpack(*line.split(), d)
    (d / "entry.js").write_bytes((HERE / "editor.js").read_bytes())
    exe = next(p for p in (d / f"node_modules/@esbuild/{TOOL}").rglob("esbuild*") if p.name in ("esbuild", "esbuild.exe"))
    exe.chmod(0o755)
    subprocess.run([exe, "entry.js", "--bundle", "--minify", "--format=iife", "--target=es2022", "--legal-comments=none", "--outfile=out.js", "--metafile=meta.json", "--log-level=warning"], cwd=d, check=True)
    (PANEL / "editor.js.gz").write_bytes(gzip.compress((d / "out.js").read_bytes(), 9, mtime=0))
    lib = PANEL / "lib"
    lib.mkdir(exist_ok=True)
    for old in lib.iterdir():
        old.unlink()
    for n, files in READY.items():
        for f in files:
            src, _, name = f.partition(">")
            for p in sorted((d / "node_modules" / n).glob(src)):
                data = p.read_bytes()
                if p.suffix in (".js", ".mjs"):  # source maps do not go to the panel
                    data = b"\n".join(x for x in data.split(b"\n") if not x.startswith(b"//# sourceMappingURL="))
                (lib / ((name or p.name) + ".gz")).write_bytes(gzip.compress(data, 9, mtime=0))
    used = set(READY)
    for f in json.loads((d / "meta.json").read_text("utf-8"))["inputs"]:
        parts = f.split("/")
        if parts[0] == "node_modules":
            used.add("/".join(parts[1:3 if parts[1].startswith("@") else 2]))
    texts = {}
    for n in sorted(used):
        lic = [p for p in (d / "node_modules" / n).iterdir() if p.name.upper().startswith("LICEN")]
        if not lic:
            sys.exit(f"the package {n} has no licence file")
        # pdf.js also comes with the licences of its fonts and decoders.
        lic += sorted(p for p in (d / "node_modules" / n).glob("*/LICENSE_*")) if n == "pdfjs-dist" else []
        for extra in lic[1:]:
            texts.setdefault(extra.read_text("utf-8").strip().replace("\r\n", "\n"), []).append(n + ": " + extra.name.removeprefix("LICENSE_"))
        texts.setdefault(lic[0].read_text("utf-8").strip().replace("\r\n", "\n"), []).append(n)
    (PANEL / "LICENSES.txt").write_text("The editor and the document viewer in the panel contain these libraries:\n" + "".join(f"\n\n==== {', '.join(n)} ====\n\n{t}\n" for t, n in texts.items()), "utf-8", newline="\n")
print("done:", (PANEL / "editor.js.gz").stat().st_size, "bytes,", len(used), "libraries")
