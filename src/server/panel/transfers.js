"use strict";
// Wysyłanie i pobieranie: kolejka, paski postępu i anulowanie.
// Duży plik idzie w częściach. Zerwana część jest ponawiana, więc przerwa w sieci nie cofa całości.

const PART = 4 << 20, LANES = 3, AHEAD = 8;
/** Po tylu ms bez postępu uznajemy połączenie za martwe, a po tylu bez sukcesu cały plik za nieudany. */
const STALL = 90000, GIVE_UP = 15 * 60000;
const SHOWN = 60;

/** Wszystkie pozycje panelu. `state`: wait, run, ok, bad, off. */
let queue = [];
let lanes = 0, folded = false, ticking = null, dirty = false;
const box = $("transfers");
const active = t => t.state === "wait" || t.state === "run";
const pause = ms => new Promise(r => setTimeout(r, ms));
const randomId = () => [...crypto.getRandomValues(new Uint8Array(16))].map(b => b.toString(16).padStart(2, "0")).join("");

// ---- żądania ----

/** PUT z postępem. Należy do pozycji `t`, więc anulowanie przerywa go razem z nią. */
function put(url, body, t, progress) {
  return new Promise((ok, no) => {
    const x = new XMLHttpRequest();
    let dog;
    const alive = () => { clearTimeout(dog); dog = setTimeout(() => x.abort(), STALL); };
    const over = e => { clearTimeout(dog); t?.calls.delete(x); no(e); };
    x.open("PUT", url);
    x.setRequestHeader("X-Broccolino", "1");
    x.upload.onprogress = e => { alive(); progress?.(e.loaded); };
    x.onerror = x.onabort = () => over(new ApiError(0, "Połączenie zostało przerwane."));
    x.onload = () => {
      let v = {};
      try { v = JSON.parse(x.responseText); } catch { /* odpowiedź pośrednika, a nie serwera */ }
      if (x.status !== 200) return over(new ApiError(x.status, v.error || (x.status === 413 ? "Serwer pośredniczący nie przyjmuje tak dużych plików." : "Błąd serwera " + x.status)));
      clearTimeout(dog);
      t?.calls.delete(x);
      ok(v);
    };
    t?.calls.add(x);
    alive();
    x.send(body);
  });
}
/** Zapis z edytora i nowe pliki. */
const putFile = (args, body) => put("/api/put?" + query(args), body).catch(e => { if (e.code === 401) signedOut(); throw e; });

/** Czy warto spróbować jeszcze raz: sieć, przeciążenie albo pośrednik, który nie doczekał odpowiedzi. */
const passing = e => [0, 408, 429, 502, 503, 504].includes(e.code);

/** Powtarza żądanie coraz rzadziej, aż się uda, ktoś je anuluje albo minie `GIVE_UP` bez żadnego postępu. */
async function stubborn(t, run) {
  for (let i = 0; ; i++) {
    try {
      const v = await run();
      t.good = Date.now();
      t.again = false;
      return v;
    } catch (e) {
      if (!active(t)) throw e;
      if (!passing(e) || Date.now() - t.good > GIVE_UP) throw e;
      // Przeglądarka tak samo zgłasza zerwaną sieć i plik, którego nie da się przeczytać.
      if (e.code === 0) await t.file.slice(0, 1).arrayBuffer().catch(() => { throw new ApiError(1, "Nie można odczytać tego pliku. Foldery wysyłaj w archiwum ZIP albo przez program na komputerze."); });
      t.again = true;
      await pause(Math.min(15000, 500 * 2 ** i));
      if (!active(t)) throw e;
    }
  }
}
async function post(path, body) {
  let r;
  try { r = await fetch("/api/" + path, { method: "POST", headers: { "X-Broccolino": "1" }, body: JSON.stringify(body) }); } catch { throw new ApiError(0, "Serwer nie odpowiada."); }
  const v = await r.json().catch(() => ({}));
  if (!r.ok) throw new ApiError(r.status, v.error || "Błąd serwera " + r.status);
  return v;
}

// ---- wysyłanie ----

const upload = (dir, file, link) => ({ up: true, name: file.name, size: file.size, file, dir, link, ...fresh() });
const fresh = () => ({ state: "wait", error: "", id: null, once: randomId(), next: 0, base: 0, got: new Set(), flying: new Map(), calls: new Set(), done: 0, closing: false, again: false, good: Date.now(), speed: 0, mark: null });

function send(dir, list) {
  // Zakończone poprzednio znikają, gdy zaczyna się coś nowego.
  if (!queue.some(active)) queue = [];
  for (const f of list) queue.push(upload(dir, f, scope.token));
  folded = false;
  pump();
}

/** Następna rzecz do zrobienia. Kilka małych plików idzie naraz, a duży w kilku częściach naraz. */
function nextJob() {
  for (const t of queue) {
    if (!t.up || !active(t)) continue;
    if (t.size <= PART) {
      if (t.state === "run") continue;
      t.state = "run";
      return [t, () => stubborn(t, () => put("/api/put?" + query({ path: inside(t.dir, t.name), time: Math.floor(t.file.lastModified / 1000), once: t.once, link: t.link }), t.file, t, n => fly(t, 0, n))).then(v => finish(t, v))];
    }
    const parts = Math.ceil(t.size / PART);
    if (t.state === "wait") {
      t.state = "run";
      return [t, async () => { t.id = (await stubborn(t, () => post("upload", { path: inside(t.dir, t.name), size: t.size, time: Math.floor(t.file.lastModified / 1000), link: t.link }))).id; }];
    }
    if (!t.id) continue;
    if (t.next < parts && t.next < t.base + AHEAD) {
      const n = t.next++, piece = t.file.slice(n * PART, (n + 1) * PART);
      return [t, async () => {
        await stubborn(t, () => put("/api/part?" + query({ id: t.id, n, link: t.link }), piece, t, b => fly(t, n, b)));
        t.flying.delete(n);
        t.got.add(n);
        t.done += piece.size;
        while (t.got.delete(t.base)) t.base++;
      }];
    }
    if (t.base === parts && !t.closing) {
      t.closing = true;
      return [t, () => stubborn(t, () => post("upload_done", { id: t.id, link: t.link })).then(v => finish(t, v))];
    }
  }
}
function fly(t, n, bytes) {
  // Bajty przyjęte przez pośrednika to też znak życia.
  t.flying.set(n, bytes);
  t.again = false;
}
function finish(t, v) {
  t.state = "ok";
  t.name = base(v.path); // zajęta nazwa dostała numer
  t.done = t.size;
  t.file = null;
  dirty = true;
}
function fail(t, e) {
  if (!active(t)) return;
  t.state = "bad";
  t.error = e.code === 401 ? "Zaloguj się ponownie." : e.message;
  drop(t);
}
/** Przerywa żądania pozycji i każe serwerowi zapomnieć to, co już dostał. */
function drop(t) {
  for (const x of [...t.calls]) x.abort();
  t.flying.clear();
  if (t.id) post("upload_cancel", { id: t.id, link: t.link }).catch(() => {});
  t.id = null;
}
function pump() {
  let job;
  while (lanes < LANES && (job = nextJob())) {
    const [t, run] = job;
    lanes++;
    run().catch(e => fail(t, e)).finally(() => { lanes--; pump(); });
  }
  tick();
}

// ---- pobieranie ----

/** Plik zapisuje sama przeglądarka, a postęp zna serwer, który go wysyła. Dzięki temu rozmiar nie ma znaczenia. */
function fetchFile(url, name) {
  if (!queue.some(active)) queue = [];
  const t = { up: false, name, url, size: 0, ...fresh(), state: "run", id: randomId() };
  queue.push(t);
  const a = el("a", { href: url + "&track=" + t.id, download: true });
  a.dataset.plain = "1";
  document.body.append(a);
  a.click();
  a.remove();
  folded = false;
  tick();
}
document.addEventListener("click", e => {
  const a = e.target.closest?.("a[href^='/api/download?']");
  if (!a || a.dataset.plain || e.ctrlKey || e.metaKey || e.shiftKey) return;
  e.preventDefault();
  const q = Object.fromEntries(a.getAttribute("href").split("?")[1].split("&").map(x => x.split("=").map(decodeURIComponent)));
  const f = q.path && shownRows().map(r => rows.get(r)).find(f => f?.path === q.path);
  const name = q.pick ? "Broccolino.zip" : q.path ? base(q.path) + (f?.dir || (!f && q.path === route().path && route().tab === "pliki") ? ".zip" : "") : (scope.link?.title || "Broccolino");
  fetchFile(a.getAttribute("href"), name);
});
async function watchDownloads() {
  const all = queue.filter(t => !t.up && active(t));
  if (!all.length) return;
  let v;
  try { v = await api("tracks", { ids: all.map(t => t.id).join(","), link: scope.token }); } catch { return; }
  for (const t of all) {
    const s = v[t.id];
    if (!active(t)) continue;
    if (!s) {
      if (Date.now() - t.good > 30000) { t.state = "bad"; t.error = "Pobieranie się nie zaczęło."; }
      continue;
    }
    t.size = s.size;
    t.done = s.sent;
    if (s.ended) { t.state = s.sent >= s.size ? "ok" : "bad"; t.error = "Pobieranie zostało przerwane."; }
  }
}

// ---- panel ----

function cancel(t) {
  if (!active(t)) return;
  t.state = "off";
  dirty = true; // mały plik mógł zdążyć się zapisać
  if (t.up) drop(t); else post("track_stop", { id: t.id, link: scope.token }).catch(() => {});
}
function retry(t) {
  if (!t.up) { queue = queue.filter(x => x !== t); return fetchFile(t.url, t.name); }
  Object.assign(t, fresh());
  pump();
}
const doneOf = t => Math.min(t.size, t.done + (active(t) ? [...t.flying.values()].reduce((a, b) => a + b, 0) : 0));

/** Średnia prędkość z ostatnich kilku sekund. */
function measure(t) {
  const now = performance.now(), d = doneOf(t);
  if (!t.mark) t.mark = [now, d];
  const dt = now - t.mark[0];
  if (dt < 900) return;
  const v = Math.max(0, d - t.mark[1]) / dt * 1000;
  t.speed = t.speed ? t.speed * 0.7 + v * 0.3 : v;
  t.mark = [now, d];
}
function lasting(s) {
  if (s < 60) return Math.max(1, Math.round(s)) + " s";
  if (s < 3600) return Math.round(s / 60) + " min";
  return Math.floor(s / 3600) + " godz. " + Math.round(s % 3600 / 60) + " min";
}
function noteOf(t) {
  if (t.state === "wait") return "czeka · " + size(t.size);
  if (t.state === "off") return "anulowano";
  if (t.state === "bad") return t.error;
  if (t.state === "ok") return (t.up ? "wysłano" : "pobrano") + " · " + size(t.size);
  if (!t.up && !t.size) return "przygotowywanie…";
  const d = doneOf(t);
  if (t.again) return size(d) + " z " + size(t.size) + " · ponawiam połączenie…";
  if (t.up && d >= t.size) return "zapisywanie na serwerze…";
  return size(d) + " z " + size(t.size) + (t.speed > 1 ? " · " + size(Math.round(t.speed)) + "/s · zostało " + lasting((t.size - d) / t.speed) : "");
}
function rowOf(t) {
  if (!t.row) {
    const small = (label, name, run) => el("button", { type: "button", class: "dots", title: label, "aria-label": label + ": " + t.name, onclick: run }, icon(name));
    t.parts = {
      name: el("span", { class: "file" }), note: el("span", { class: "soft small" }), bar: el("progress", { max: "1", "aria-label": t.name }),
      stop: small("Anuluj", "close", () => { cancel(t); pump(); }), again: el("button", { type: "button", class: "quiet", onclick: () => retry(t) }, "Ponów"),
    };
    t.row = el("li", {}, el("div", { class: "name" }, t.parts.name, t.parts.bar, t.parts.note), t.parts.again, t.parts.stop);
  }
  const p = t.parts, part = t.state === "ok" ? 1 : t.size ? doneOf(t) / t.size : 0;
  p.name.textContent = (t.up ? "↑ " : "↓ ") + t.name;
  p.name.title = t.name;
  p.note.textContent = noteOf(t);
  p.bar.value = part;
  p.bar.hidden = t.state !== "run";
  p.stop.hidden = !active(t);
  p.again.hidden = t.state !== "bad" && t.state !== "off";
  t.row.className = t.state;
  return t.row;
}
let head;
function draw() {
  box.hidden = !queue.length;
  if (!queue.length) return;
  if (!head) {
    head = {
      title: el("strong", {}), bar: el("progress", { max: "1", "aria-label": "Postęp wszystkich plików" }), list: el("ul", {}),
      more: el("p", { class: "soft small" }),
      all: el("button", { type: "button", class: "quiet red", onclick: () => { queue.forEach(cancel); pump(); } }, "Anuluj wszystko"),
      again: el("button", { type: "button", class: "quiet", onclick: () => queue.filter(t => t.state === "bad").forEach(retry) }, "Ponów nieudane"),
      fold: el("button", { type: "button", class: "dots", onclick: () => { folded = !folded; draw(); } }, icon("arrow")),
      close: el("button", { type: "button", class: "dots", title: "Zamknij", "aria-label": "Zamknij listę", onclick: () => { queue = []; draw(); } }, icon("close")),
    };
    box.replaceChildren(el("div", { class: "head" }, head.title, head.all, head.again, head.fold, head.close), head.bar, head.list, head.more);
  }
  const live = queue.filter(active), count = s => queue.filter(t => t.state === s).length, ok = count("ok"), bad = count("bad"), off = count("off");
  const total = queue.filter(t => t.state !== "off" && t.state !== "bad"), sum = total.reduce((a, t) => a + t.size, 0), part = sum ? total.reduce((a, t) => a + doneOf(t), 0) / sum : 0;
  const what = queue.every(t => t.up) ? "Wysyłanie" : queue.some(t => t.up) ? "Przesyłanie" : "Pobieranie";
  head.title.textContent = live.length ? Math.floor(part * 100) + "% · " + what.toLowerCase() + (queue.length > 1 ? " " + ok + "/" + queue.length : "")
    : [bad && "nieudane: " + bad, ok && "gotowe: " + ok, off && "anulowane: " + off].filter(Boolean).join(", ").replace(/^./, c => c.toUpperCase());
  head.bar.value = part;
  head.bar.hidden = !live.length || queue.length < 2;
  head.all.hidden = !live.length;
  head.again.hidden = !!live.length || bad < 2;
  head.close.hidden = !!live.length;
  box.classList.toggle("folded", folded);
  head.fold.title = folded ? "Rozwiń" : "Zwiń";
  head.fold.setAttribute("aria-label", head.fold.title + " listę");
  head.fold.setAttribute("aria-expanded", !folded);
  // Przy tysiącach plików lista pokazuje to, co się dzieje, a resztę liczy.
  const order = { run: 0, bad: 1, wait: 2, ok: 3, off: 4 };
  const shown = queue.length <= SHOWN ? queue : [...queue].sort((a, b) => order[a.state] - order[b.state]).slice(0, SHOWN);
  const nodes = shown.map(rowOf);
  if (nodes.length !== head.list.children.length || nodes.some((n, i) => head.list.children[i] !== n)) head.list.replaceChildren(...nodes);
  head.more.hidden = queue.length <= SHOWN;
  head.more.textContent = "…i jeszcze " + files(queue.length - shown.length);
}
/** Odświeża panel, dopóki coś się dzieje, a listę plików po każdej porcji nowych. */
function tick() {
  draw();
  if (ticking || !queue.some(active)) return;
  ticking = setInterval(async () => {
    queue.forEach(t => t.state === "run" && measure(t));
    await watchDownloads();
    draw();
    const over = !queue.some(active);
    if (over) { clearInterval(ticking); ticking = null; }
    if (dirty && !editing && !dialog.open && !popup.matches(":popover-open") && (over || Date.now() - refreshed > 4000)) {
      dirty = false;
      refreshed = Date.now();
      if (["pliki", undefined].includes(route().tab)) render();
    }
  }, 500);
}
let refreshed = 0;
addEventListener("beforeunload", e => { if (queue.some(t => t.up && active(t))) e.preventDefault(); });
