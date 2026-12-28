"use strict";
// Uploading and downloading: the queue, progress bars and cancelling. A large file goes in parts. A broken part is
// repeated, so a network break does not set the whole back.

const PART = 4 << 20, LANES = 3, AHEAD = 8;
/** After this many ms without progress a connection is considered dead, and after this many without success the whole file failed. */
const STALL = 90000, GIVE_UP = 15 * 60000;
const SHOWN = 60;

/** All items of the panel. `state`: wait, run, ok, bad, off. */
let queue = [];
let lanes = 0, folded = false, ticking = null, dirty = false;
const box = $("transfers");
const active = t => t.state === "wait" || t.state === "run";
const pause = ms => new Promise(r => setTimeout(r, ms));
const randomId = () => [...crypto.getRandomValues(new Uint8Array(16))].map(b => b.toString(16).padStart(2, "0")).join("");

// ---- requests ----

/** A PUT with progress. It belongs to the item `t`, so cancelling breaks it together with the item. */
function put(url, body, t, progress) {
  return new Promise((ok, no) => {
    const x = new XMLHttpRequest();
    let dog;
    const alive = () => { clearTimeout(dog); dog = setTimeout(() => x.abort(), STALL); };
    const over = e => { clearTimeout(dog); t?.calls.delete(x); no(e); };
    x.open("PUT", url);
    x.setRequestHeader("X-Broccolino", "1");
    x.upload.onprogress = e => { alive(); progress?.(e.loaded); };
    x.onerror = x.onabort = () => over(new ApiError(0, T("The connection was interrupted.")));
    x.onload = () => {
      let v = {};
      try { v = JSON.parse(x.responseText); } catch { /* the answer of a proxy, not of the server */ }
      if (x.status !== 200) return over(new ApiError(x.status, v.error || (x.status === 413 ? T("The proxy server does not accept files this large.") : T("Server error {}", x.status))));
      clearTimeout(dog);
      t?.calls.delete(x);
      ok(v);
    };
    t?.calls.add(x);
    alive();
    x.send(body);
  });
}
/** Saving from the editor and new files. */
const putFile = (args, body) => put("/api/put?" + query(args), body).catch(e => { if (e.code === 401) signedOut(); throw e; });

/** Whether it is worth trying again: the network, overload, or a proxy that did not live to see the answer. */
const passing = e => [0, 408, 429, 502, 503, 504].includes(e.code);

/** Repeats a request less and less often until it succeeds, somebody cancels it, or `GIVE_UP` passes without any progress. */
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
      // The browser reports a broken network and a file that cannot be read in the same way.
      if (e.code === 0) await t.file.slice(0, 1).arrayBuffer().catch(() => { throw new ApiError(1, T("This file cannot be read. Send folders as a ZIP archive or through the program on your computer.")); });
      t.again = true;
      await pause(Math.min(15000, 500 * 2 ** i));
      if (!active(t)) throw e;
    }
  }
}
async function post(path, body) {
  let r;
  try { r = await fetch("/api/" + path, { method: "POST", headers: { "X-Broccolino": "1" }, body: JSON.stringify(body) }); } catch { throw new ApiError(0, T("The server is not responding.")); }
  const v = await r.json().catch(() => ({}));
  if (!r.ok) throw new ApiError(r.status, v.error || T("Server error {}", r.status));
  return v;
}

// ---- uploading ----

const upload = (dir, file, link) => ({ up: true, name: file.name, size: file.size, file, dir, link, ...fresh() });
const fresh = () => ({ state: "wait", error: "", id: null, once: randomId(), next: 0, base: 0, got: new Set(), flying: new Map(), calls: new Set(), done: 0, closing: false, again: false, good: Date.now(), speed: 0, mark: null });

function send(dir, list) {
  // Those finished earlier disappear when something new begins.
  if (!queue.some(active)) queue = [];
  for (const f of list) queue.push(upload(dir, f, scope.token));
  folded = false;
  pump();
}

/** The next thing to do. Several small files go at once, and a large one goes in several parts at once. */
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
  // Bytes accepted by a proxy are a sign of life too.
  t.flying.set(n, bytes);
  t.again = false;
}
function finish(t, v) {
  t.state = "ok";
  t.name = base(v.path); // a taken name got a number
  t.done = t.size;
  t.file = null;
  dirty = true;
}
function fail(t, e) {
  if (!active(t)) return;
  t.state = "bad";
  t.error = e.code === 401 ? T("Sign in again.") : e.message;
  drop(t);
}
/** Breaks the requests of an item and tells the server to forget what it already got. */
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

// ---- downloading ----

/** The browser saves the file by itself, and the server that sends it knows the progress. That is why the size does not matter. */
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
  const name = q.pick ? "Broccolino.zip" : q.path ? base(q.path) + (f?.dir || (!f && q.path === route().path && route().tab === "files") ? ".zip" : "") : (scope.link?.title || "Broccolino");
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
      if (Date.now() - t.good > 30000) { t.state = "bad"; t.error = T("The download did not start."); }
      continue;
    }
    t.size = s.size;
    t.done = s.sent;
    if (s.ended) { t.state = s.sent >= s.size ? "ok" : "bad"; t.error = T("The download was interrupted."); }
  }
}

// ---- the panel ----

function cancel(t) {
  if (!active(t)) return;
  t.state = "off";
  dirty = true; // a small file may have managed to get saved
  if (t.up) drop(t); else post("track_stop", { id: t.id, link: scope.token }).catch(() => {});
}
function retry(t) {
  if (!t.up) { queue = queue.filter(x => x !== t); return fetchFile(t.url, t.name); }
  Object.assign(t, fresh());
  pump();
}
const doneOf = t => Math.min(t.size, t.done + (active(t) ? [...t.flying.values()].reduce((a, b) => a + b, 0) : 0));

/** The average speed of the last few seconds. */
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
  return T("{} h {} min", Math.floor(s / 3600), Math.round(s % 3600 / 60));
}
function noteOf(t) {
  if (t.state === "wait") return T("waiting · {}", size(t.size));
  if (t.state === "off") return T("cancelled");
  if (t.state === "bad") return t.error;
  if (t.state === "ok") return (t.up ? T("uploaded") : T("downloaded")) + " · " + size(t.size);
  if (!t.up && !t.size) return T("preparing…");
  const d = doneOf(t);
  if (t.again) return T("{} of {} · reconnecting…", size(d), size(t.size));
  if (t.up && d >= t.size) return T("saving on the server…");
  return T("{} of {}{}", size(d), size(t.size), (t.speed > 1 ? T(" · {}/s · {} left", size(Math.round(t.speed)), lasting((t.size - d) / t.speed)) : ""));
}
function rowOf(t) {
  if (!t.row) {
    const small = (label, name, run) => el("button", { type: "button", class: "dots", title: label, "aria-label": label + ": " + t.name, onclick: run }, icon(name));
    t.parts = {
      name: el("span", { class: "file" }), note: el("span", { class: "soft small" }), bar: el("progress", { max: "1", "aria-label": t.name }),
      stop: small(T("Cancel"), "close", () => { cancel(t); pump(); }), again: el("button", { type: "button", class: "quiet", onclick: () => retry(t) }, T("Retry")),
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
      title: el("strong", {}), bar: el("progress", { max: "1", "aria-label": T("Progress of all files") }), list: el("ul", {}),
      more: el("p", { class: "soft small" }),
      all: el("button", { type: "button", class: "quiet red", onclick: () => { queue.forEach(cancel); pump(); } }, T("Cancel all")),
      again: el("button", { type: "button", class: "quiet", onclick: () => queue.filter(t => t.state === "bad").forEach(retry) }, T("Retry failed")),
      fold: el("button", { type: "button", class: "dots", onclick: () => { folded = !folded; draw(); } }, icon("arrow")),
      close: el("button", { type: "button", class: "dots", title: T("Close"), "aria-label": T("Close the list"), onclick: () => { queue = []; draw(); } }, icon("close")),
    };
    box.replaceChildren(el("div", { class: "head" }, head.title, head.all, head.again, head.fold, head.close), head.bar, head.list, head.more);
  }
  const live = queue.filter(active), count = s => queue.filter(t => t.state === s).length, ok = count("ok"), bad = count("bad"), off = count("off");
  const total = queue.filter(t => t.state !== "off" && t.state !== "bad"), sum = total.reduce((a, t) => a + t.size, 0), part = sum ? total.reduce((a, t) => a + doneOf(t), 0) / sum : 0;
  const what = queue.every(t => t.up) ? T("Uploading") : queue.some(t => t.up) ? T("Transferring") : T("Downloading");
  head.title.textContent = live.length ? Math.floor(part * 100) + "% · " + what.toLowerCase() + (queue.length > 1 ? " " + ok + "/" + queue.length : "")
    : [bad && T("failed: {}", bad), ok && T("done: {}", ok), off && T("cancelled: {}", off)].filter(Boolean).join(", ").replace(/^./, c => c.toUpperCase());
  head.bar.value = part;
  head.bar.hidden = !live.length || queue.length < 2;
  head.all.hidden = !live.length;
  head.again.hidden = !!live.length || bad < 2;
  head.close.hidden = !!live.length;
  box.classList.toggle("folded", folded);
  head.fold.title = folded ? T("Expand") : T("Collapse");
  head.fold.setAttribute("aria-label", T("{} the list", head.fold.title));
  head.fold.setAttribute("aria-expanded", !folded);
  // With thousands of files the list shows what is going on and counts the rest.
  const order = { run: 0, bad: 1, wait: 2, ok: 3, off: 4 };
  const shown = queue.length <= SHOWN ? queue : [...queue].sort((a, b) => order[a.state] - order[b.state]).slice(0, SHOWN);
  const nodes = shown.map(rowOf);
  if (nodes.length !== head.list.children.length || nodes.some((n, i) => head.list.children[i] !== n)) head.list.replaceChildren(...nodes);
  head.more.hidden = queue.length <= SHOWN;
  head.more.textContent = T("…and {} more", files(queue.length - shown.length));
}
/** Refreshes the panel as long as something is going on, and the file list after every batch of new ones. */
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
      if (["files", undefined].includes(route().tab)) render();
    }
  }, 500);
}
let refreshed = 0;
addEventListener("beforeunload", e => { if (queue.some(t => t.up && active(t))) e.preventDefault(); });
