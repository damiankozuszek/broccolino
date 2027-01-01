"use strict";
// Viewing documents, read only: PDF (drawn by our server, or by pdf.js when the server cannot open it), Word (docx-preview), and
// spreadsheets and presentations read straight from their XML. The document does not go to any other server.

const DOC_MAX = 64 << 20;
const wordName = n => /\.(docx|docm|dotx|dotm)$/i.test(n);
const sheetName = n => /\.(xlsx|xlsm|xltx|xltm|ods|ots)$/i.test(n);
const slidesName = n => /\.(pptx|pptm|potx|potm|ppsx|ppsm)$/i.test(n);
const officeName = n => wordName(n) || sheetName(n) || slidesName(n);

/** Cleans up after an open document: stops the drawing and releases images. */
let closeDoc = null;
function leaveDoc() { closeDoc?.(); closeDoc = null; }

/** The scripts of the libraries are downloaded only when needed. */
const scripts = new Map();
function script(src) {
  if (!scripts.has(src)) scripts.set(src, new Promise((ok, no) => document.head.append(el("script", { src, onload: ok, onerror: () => { scripts.delete(src); no(new Error(T("The viewer could not be loaded."))); } }))));
  return scripts.get(src);
}

/** A strip with the zoom and a scrolled field; `scaled(z)` sets the zoom, `fit()` gives the first one: 100%, or less when the document is wider than the window.
 * `wheel()` says whether the mouse wheel zooms also without Ctrl. `table()` is the place where pages lie freely, if there is one, and `range()` the smallest and the largest zoom. */
function viewer(line, { scaled, fit, tools = [], kind = "", wheel = () => false, table = () => null, range = () => [0.1, 5] }) {
  const box = el("div", { class: "doc " + kind, tabindex: "0" }), much = el("button", { type: "button", class: "tool", title: T("Original size"), onclick: () => set(null) });
  let z = 1, auto = true;
  const limit = z => { const [least, most] = range(); return Math.min(most, Math.max(least, z)); };
  const set = (to, at) => {
    auto = to === null;
    const free = table();
    if (free) {
      // The point under the pointer stays in place, also when it is beside the pages; for the buttons it is the middle.
      const r = box.getBoundingClientRect(), back = free.hold(at?.clientX ?? r.left + box.clientWidth / 2, at?.clientY ?? (auto ? r.top : r.top + box.clientHeight / 2));
      z = limit(auto ? fit() : to);
      much.textContent = (z < 0.1 ? (z * 100).toFixed(1) : Math.round(z * 100)) + "%";
      scaled(z);
      return back(auto);
    }
    // The place under the pointer stays there. Pages are measured one by one, because the gaps between them do not grow.
    const middle = box.getBoundingClientRect().left + box.clientWidth / 2;
    const held = at && ([0, 10, -10].map(d => document.elementFromPoint(middle, at.clientY + d)?.closest(".sheet")).find(Boolean) || box.firstElementChild), was = held?.getBoundingClientRect();
    // We stay in the same place of the document: when zooming the middle counts, when going back to the first zoom the top.
    const part = auto ? 0 : box.clientHeight / 2, spot = (box.scrollTop + part) / (box.scrollHeight || 1);
    z = limit(auto ? fit() : to);
    much.textContent = (z < 0.1 ? (z * 100).toFixed(1) : Math.round(z * 100)) + "%";
    scaled(z);
    if (!was?.width || !was.height) return void (box.scrollTop = spot * box.scrollHeight - part);
    const is = held.getBoundingClientRect();
    box.scrollLeft += is.left + (at.clientX - was.left) / was.width * is.width - at.clientX;
    box.scrollTop += is.top + (at.clientY - was.top) / was.height * is.height - at.clientY;
  };
  const by = (label, title, k) => el("button", { type: "button", class: "tool", title, "aria-label": title, onclick: () => set(z * k) }, label);
  box.addEventListener("wheel", e => { if (e.ctrlKey || wheel()) { e.preventDefault(); set(z * Math.exp(-Math.max(-200, Math.min(200, e.deltaY)) / 500), e); } }, { passive: false });
  let width = 0;
  const watch = new ResizeObserver(() => {
    const by = box.clientWidth - width;
    if (!box.clientWidth) return;
    if (!auto) table()?.resized(width ? by : 0);
    if (Math.abs(by) > 1) { width = box.clientWidth; if (auto) set(null); }
  });
  const view = [line(), el("div", { class: "editor paper" }, el("div", { class: "strip" }, by("−", T("Zoom out"), 1 / 1.2), much, by("+", T("Zoom in"), 1.2), ...tools), box)];
  view.box = box;
  view.watch = () => watch.observe(box);
  view.unwatch = () => watch.disconnect();
  view.fit = () => set(null);
  return view;
}

/** Buttons with icons, of which one is pressed; `list`: value, icon and description of each. The first is the default. */
function choice(key, list, changed) {
  let saved = null;
  try { saved = localStorage.getItem(key); } catch { /* the browser keeps nothing */ }
  const c = { value: list.some(x => x[0] === saved) ? saved : list[0][0] };
  const mark = () => [...c.box.children].forEach((b, i) => b.setAttribute("aria-pressed", String(list[i][0] === c.value)));
  c.box = el("span", { class: "modes m-" + key, role: "group" }, ...list.map(([value, name, title]) => el("button", { type: "button", class: "tool", title, "aria-label": title, onclick: () => {
    if (c.value === value) return;
    c.value = value;
    try { localStorage.setItem(key, value); } catch { /* the choice works until the document is closed */ }
    mark();
    changed?.();
  } }, icon(name))));
  mark();
  return c;
}

/** The left mouse button moves the document like a hand moves paper. With Shift it selects text as usual.
 * `on()` says whether it works now; `spot()` and `place(x, y)` tell and change where the document is. */
function hand(box, on, spot, place) {
  let from = null, moved = false;
  box.addEventListener("pointerdown", e => {
    const r = box.getBoundingClientRect();
    moved = false;
    if (!on() || e.pointerType !== "mouse" || e.button || e.shiftKey || e.clientX - r.left > box.clientWidth || e.clientY - r.top > box.clientHeight) return;
    from = { x: e.clientX, y: e.clientY, at: spot() };
  });
  box.addEventListener("mousedown", e => {
    if (on() && !from && e.shiftKey && !e.button) {
      // Shift alone would select from the previous place, so the selection has to begin here.
      const at = document.caretPositionFromPoint?.(e.clientX, e.clientY), r = !at && document.caretRangeFromPoint?.(e.clientX, e.clientY);
      if (at?.offsetNode) getSelection().collapse(at.offsetNode, at.offset); else if (r) getSelection().collapse(r.startContainer, r.startOffset);
    }
    if (!from) return;
    e.preventDefault(); // no selecting of text and no dragging of links
    getSelection().removeAllRanges();
    box.focus({ preventScroll: true });
  });
  box.addEventListener("pointermove", e => {
    if (!from) return;
    const x = e.clientX - from.x, y = e.clientY - from.y;
    // A small movement is still a click, for example on a link.
    if (!moved && Math.hypot(x, y) < 5) return;
    if (!moved) { moved = true; box.setPointerCapture(e.pointerId); box.classList.add("held"); }
    place(from.at.x + x, from.at.y + y);
  });
  const drop = () => { from = null; box.classList.remove("held"); };
  box.addEventListener("pointerup", drop);
  box.addEventListener("pointercancel", drop);
  box.addEventListener("click", e => { if (moved) { e.preventDefault(); e.stopPropagation(); moved = false; } }, true);
}

/** A link from a document: only to pages and mail, always in a new tab. */
function outside(url) {
  try { return /^(https?|mailto|tel):$/.test(new URL(url).protocol) ? url : null; } catch { return null; }
}

// ---- PDF ----

const PX = 96 / 72;

/** The pages drawn by the server: only the part that is on the screen comes, so the size of the file does not matter. */
async function serverSheets(path) {
  const { pages } = await api("sheets", { path, link: scope.token });
  return {
    pages: pages.map(([w, h]) => ({ w, h })),
    async picture(n, part) {
      const r = await fetch("/api/sheet?" + query({ path, page: n, ...part, link: scope.token })).catch(() => { throw new ApiError(0, T("The server is not responding. Check your connection and try again.")); });
      if (r.status === 401) signedOut();
      if (!r.ok) throw new ApiError(r.status, (await r.json().catch(() => ({}))).error || T("Server error {}", r.status));
      const c = el("canvas", { width: part.w, height: part.h });
      c.getContext("bitmaprenderer").transferFromImageBitmap(await createImageBitmap(await r.blob()));
      return c;
    },
    words: n => api("sheet_text", { path, page: n, link: scope.token }),
    find: (q, from, back) => api("sheet_text", { path, page: from, q, back: back ? 1 : undefined, link: scope.token }),
    close() { },
  };
}

let pdfLib = null;
const loadPdf = () => pdfLib ??= import("/pdf/pdf.mjs").then(m => { m.GlobalWorkerOptions.workerSrc = "/pdf/pdf.worker.mjs"; return m; }, () => { pdfLib = null; throw new Error(T("The PDF viewer could not be loaded.")); });

/** The same done by the browser, for documents that the server does not open, for example those with a password. */
async function browserSheets(file, head) {
  const lib = await loadPdf();
  // We download only the pieces that are needed, so a large file opens right away.
  const range = new lib.PDFDataRangeTransport(file.size, head);
  range.requestDataRange = (a, b) => file.all(a, Math.min(b, file.size) - a).then(d => {
    // When the document is closed, nobody waits for this piece any more.
    if (!task.destroyed) try { range.onDataRange(a, d); } catch { /* the page it was needed for has left the screen */ }
  }, e => { if (!task.destroyed) { failed(e); task.destroy(); } });
  const task = lib.getDocument({ range, rangeChunkSize: 262144, disableAutoFetch: true, disableStream: true, useWasm: false, wasmUrl: "/pdf/", standardFontDataUrl: "/pdf/", enableXfa: false });
  task.onPassword = (send, why) => {
    const [row, pass] = input(T("Document password"), { type: "password", required: true, autocomplete: "off" });
    let given = false;
    openDialog(T("This PDF is protected with a password"), why === 2 && el("p", { class: "error" }, T("This password does not match.")), form(T("Open"), async () => { given = true; dialog.close(); send(pass.value); }, row));
    dialog.addEventListener("close", () => { if (!given) send(new Error(T("It cannot be opened without the password."))); }, { once: true });
  };
  let pdf;
  try { pdf = await task.promise; } catch (e) { task.destroy(); throw new Error(e.name === "InvalidPDFException" ? T("This PDF file is damaged.") : T("This PDF could not be opened. {}", e.message)); }
  const first = (await pdf.getPage(1)).getViewport({ scale: 1 }), texts = [], page = n => pdf.getPage(n + 1);
  return {
    pages: Array.from({ length: pdf.numPages }, () => ({ w: first.width, h: first.height })),
    /** The other pages are measured only when they are seen. */
    async measure(n) { const v = (await page(n)).getViewport({ scale: 1 }); return { w: v.width, h: v.height }; },
    async picture(n, { scale, x, y, w, h }) {
      const p = await page(n), canvas = el("canvas", { width: w, height: h });
      await p.render({ canvas, viewport: p.getViewport({ scale, offsetX: -x, offsetY: -y }) }).promise;
      return canvas;
    },
    async words(n) {
      const p = await page(n), v = p.getViewport({ scale: 1 }), m = lib.Util.transform;
      const text = (await p.getTextContent()).items.filter(t => t.str?.trim()).map(t => { const a = m(v.transform, t.transform); return { t: t.str, x: a[4], y: a[5], a: Math.atan2(a[1], a[0]), w: t.width, h: Math.hypot(a[2], a[3]) }; });
      const links = (await p.getAnnotations()).filter(a => a.subtype === "Link" && (a.url || a.dest)).map(a => {
        const [[x1, y1], [x2, y2]] = [v.convertToViewportPoint(a.rect[0], a.rect[1]), v.convertToViewportPoint(a.rect[2], a.rect[3])];
        return { at: [Math.min(x1, x2), Math.min(y1, y2), Math.abs(x2 - x1), Math.abs(y2 - y1)], to: a.url ? { url: a.url } : { dest: a.dest } };
      });
      return { text, links };
    },
    async place(dest) {
      const d = typeof dest === "string" ? await pdf.getDestination(dest) : dest;
      return !d ? null : typeof d[0] === "number" ? d[0] : pdf.getPageIndex(d[0]);
    },
    async find(q, from, back) {
      const plain = s => s.toLowerCase().replace(/\s+/g, " "), all = pdf.numPages;
      for (let i = 0; i < all; i++) {
        const n = (from + (back ? all - i : i)) % all;
        texts[n] ??= plain((await (await page(n)).getTextContent()).items.map(t => t.str + (t.hasEOL ? " " : "")).join(""));
        if (texts[n].includes(plain(q))) return n;
      }
      return null;
    },
    close: () => task.destroy(),
  };
}

/** Points of one picture: a page up to this size is drawn whole, and a larger one only where it is seen. */
const WHOLE_PAGE = 6e6, PIECE = 12e6, FAR = 1.5e6;
/** Browsers measure places up to about 17 million points, and the longest side of a page may take this much of it. */
const LONGEST = 3e6;
/** The text layer is laid out four times larger than the page, because browsers do not like tiny letters. */
const FINE = 4;

async function pdfView(file, head, line) {
  let source;
  try { source = await serverSheets(file.path); } catch (e) { if (e.code !== 422) throw e; source = await browserSheets(file, head); }
  let zoom = 1, now = 1, query = "", later = 0;
  // Three separate choices, remembered in this browser: the layout of pages, the left mouse button and the wheel.
  const layout = choice("pages", [["strip", "pages", T("All pages in a strip")], ["single", "page", T("One page at a time")]], () => arrange());
  const button = choice("drag", [["pan", "hand", T("The left mouse button moves the document")], ["select", "cursor", T("The left mouse button selects text")]], () => box.classList.toggle("pan", button.value === "pan"));
  const roll = choice("wheel", [["scroll", "scroll", T("The mouse wheel scrolls")], ["zoom", "zoom", T("The mouse wheel zooms")]]);
  const pages = source.pages.map(({ w, h }, i) => { const ink = el("div", { class: "ink" }); return { n: i + 1, w, h, ink, el: el("div", { class: "sheet", "data-n": i + 1 }, ink) }; });
  const count = el("input", { class: "page-no", inputmode: "numeric", "aria-label": T("Page number"), value: 1, onchange: () => go(Number(count.value) || now) });
  const find = el("input", { type: "search", placeholder: T("search in the document"), "aria-label": T("Search in the document"), onkeydown: e => { if (e.key === "Enter") { e.preventDefault(); search(e.shiftKey).catch(failed); } } });
  const size1 = p => {
    p.el.style.width = p.w * PX * zoom + "px"; p.el.style.height = p.h * PX * zoom + "px";
    for (const x of [p.far, p.piece]) if (x) lay(x);
    if (p.layer) p.layer.style.transform = `scale(${zoom * PX / FINE})`;
  };
  const view = viewer(line, {
    kind: "pdf",
    wheel: () => roll.value === "zoom",
    table: () => free && { hold, resized: by => { const s = spot(); place(s.x + by / 2, s.y); sharpen(); } },
    tools: [layout.box, button.box, roll.box, el("span", { class: "soft small count" }, count, " / " + pages.length), find],
    fit: () => Math.min(1, (view.box.clientWidth - 24) / (Math.max(...pages.map(p => p.w)) * PX)),
    range: () => [0.01, LONGEST / (Math.max(...pages.map(p => Math.max(p.w, p.h))) * PX)],
    // The pages grow at once, and are drawn sharp when the wheel stops.
    scaled: z => { zoom = z; few(); pages.forEach(size1); clearTimeout(later); later = setTimeout(sharpen, 120); },
  });
  const box = view.box;
  const board = el("div", { class: "board" }, ...pages.map(p => p.el));
  box.append(board);
  // With a mouse the pages lie on a table without edges: they can be moved and zoomed anywhere, also out of sight. Around them
  // there is always one empty window, and more when it is needed. Fingers keep the scrolling of the system.
  const free = matchMedia("(hover: hover)").matches;
  let pad = { l: 0, r: 0, t: 0, b: 0 };
  const spot = () => ({ x: pad.l - box.scrollLeft, y: pad.t - box.scrollTop, w: board.offsetWidth - pad.l - pad.r, h: board.offsetHeight - pad.t - pad.b });
  /** Puts the upper left corner of the pages at this point of the window. */
  function place(x, y) {
    if (free) {
      const { w, h } = spot(), W = box.clientWidth, H = box.clientHeight, far = n => Math.ceil(Math.min(LONGEST, n));
      const now = { l: far(Math.max(W, x)), r: far(Math.max(W, W - x - w)), t: far(Math.max(H, y)), b: far(Math.max(H, H - y - h)) };
      if (Object.keys(now).some(k => now[k] !== pad[k])) { pad = now; board.style.padding = [pad.t, pad.r, pad.b, pad.l].map(n => n + "px").join(" "); }
    }
    box.scrollTo(pad.l - x, pad.t - y);
  }
  /** Remembers what is at this point of the screen; the function returned puts it there again after a change of size. */
  function hold(X, Y) {
    let p = null, least = Infinity, was;
    for (const q of pages) {
      const r = q.el.getBoundingClientRect(), d = Math.max(r.top - Y, Y - r.bottom);
      if (r.height && d < least) { least = d; p = q; was = r; }
    }
    if (p) held = p.n;
    return middle => {
      const s = spot(), is = p?.el.getBoundingClientRect(), W = box.clientWidth, H = box.clientHeight;
      const x = p ? s.x + X - is.left - (X - was.left) / was.width * is.width : 0, y = p ? s.y + Y - is.top - (Y - was.top) / was.height * is.height : 0;
      // Going back to the original size also brings back pages that got lost.
      if (middle) place((W - s.w) / 2, Math.min(0, Math.max(H - s.h, y))); else place(x, y);
    };
  }
  /** At an enormous zoom a strip of all pages would be longer than a browser can measure, so only the neighbours stay in it. */
  let held = 1, kept = 0;
  function few() {
    const long = layout.value !== "single" && pages.reduce((n, p) => n + p.h, 0) * PX * zoom > LONGEST, mid = long ? Math.min(pages.length, Math.max(1, held)) : 0;
    if (mid === kept) return;
    kept = mid;
    pages.forEach(p => p.el.classList.toggle("away", !!mid && Math.abs(p.n - mid) > 1));
  }
  const show = p => { p.on = true; sharpen(); };
  const hide = p => { p.on = false; p.far = p.piece = p.layer = null; p.ink.replaceChildren(); };
  function go(n, end) {
    const p = pages[Math.min(pages.length, Math.max(1, n)) - 1];
    held = p.n;
    few();
    const old = spot(), put = y => {
      const s = spot(), W = box.clientWidth, x = old.x + (old.w - s.w) / 2;
      place(x < W - 20 && x + s.w > 20 ? x : (W - s.w) / 2, y(s));
    };
    if (layout.value !== "single") return put(s => s.y + 8 - p.el.getBoundingClientRect().top + box.getBoundingClientRect().top);
    now = p.n;
    if (document.activeElement !== count) count.value = now;
    for (const q of pages) {
      q.el.classList.toggle("now", q === p);
      // The neighbours are drawn in advance, so turning a page does not blink.
      const on = Math.abs(q.n - now) < 2;
      if (on && !q.on) show(q); else if (!on && q.on) hide(q);
    }
    put(s => end ? Math.min(0, box.clientHeight - s.h) : 0);
    sharpen();
  }
  /** Puts the pages in order for the chosen way of viewing, at the page seen now. */
  function arrange() {
    const n = now;
    near.disconnect();
    pages.forEach(p => { if (p.on) hide(p); });
    box.classList.toggle("single", layout.value === "single");
    go(n);
    if (layout.value !== "single") { now = n; count.value = n; pages.forEach(p => near.observe(p.el)); }
  }
  /** With one page at a time: turns the page when there is nothing more to scroll in this direction. */
  const edge = by => { const s = spot(); return by > 0 ? s.y + s.h <= box.clientHeight + 2 : s.y >= -1; };
  const turn = by => now + by >= 1 && now + by <= pages.length && (go(now + by, by < 0), true);
  let pushed = 0, turned = 0;
  box.addEventListener("wheel", e => {
    if (layout.value !== "single" || roll.value === "zoom" || e.ctrlKey || e.shiftKey || !e.deltaY) return;
    const by = Math.sign(e.deltaY);
    if (!edge(by) || !pages[now - 1 + by]) { pushed = 0; return; }
    e.preventDefault();
    pushed = Math.sign(pushed) === by ? pushed + e.deltaY : e.deltaY;
    if (Math.abs(pushed) < 40 || e.timeStamp - turned < 150) return;
    pushed = 0;
    if (turn(by)) turned = e.timeStamp;
  }, { passive: false });
  box.addEventListener("keydown", e => {
    if (layout.value !== "single" || e.target !== box || e.ctrlKey || e.altKey || e.metaKey) return;
    const by = { ArrowDown: 1, PageDown: 1, " ": e.shiftKey ? -1 : 1, ArrowUp: -1, PageUp: -1, ArrowRight: 2, ArrowLeft: -2 }[e.key];
    // The arrows to the sides move a page wider than the window first.
    if (!by || (Math.abs(by) === 2 ? spot().w > box.clientWidth + 1 : !edge(by) || !pages[now - 1 + by])) return;
    e.preventDefault();
    if (Math.abs(by) === 2) go(now + by / 2); else turn(by);
  });
  let finger = null;
  box.addEventListener("touchstart", e => { finger = layout.value === "single" && e.touches.length === 1 ? { y: e.touches[0].clientY, up: edge(-1), down: edge(1) } : null; }, { passive: true });
  box.addEventListener("touchend", e => {
    const d = finger ? finger.y - e.changedTouches[0].clientY : 0;
    if (d > 60 && finger.down) turn(1); else if (d < -60 && finger.up) turn(-1);
    finger = null;
  }, { passive: true });
  box.classList.toggle("pan", button.value === "pan");
  hand(box, () => button.value === "pan", spot, place);

  // ---- drawing ----

  // Every page on the screen has one picture in exactly its points, aligned to them, so nothing is smoothed by the browser.
  // When the page is large, the picture covers what is seen and some margin, and under it lies a small picture of the whole
  // page, seen for a moment when the page is moved quickly.

  /** Lays a picture on its place of the page, whatever the zoom is now. */
  function lay(x) {
    const k = zoom * PX / x.scale;
    Object.assign(x.canvas.style, { left: x.x * k + "px", top: x.y * k + "px", width: x.w * k + "px", height: x.h * k + "px" });
  }
  /** Points of the screen in one point of the page layout: fingers can enlarge the whole window too. */
  const dense = () => (window.devicePixelRatio || 1) * (visualViewport?.scale || 1);
  /** What of the page is seen, in points of its picture, enlarged by this part of the window on every side. */
  function seen(p, more) {
    const b = box.getBoundingClientRect(), v = visualViewport, r = p.el.getBoundingClientRect(), d = dense();
    const [l, t, R, B] = v && v.scale > 1.01 ? [Math.max(b.left, v.offsetLeft), Math.max(b.top, v.offsetTop), Math.min(b.right, v.offsetLeft + v.width), Math.min(b.bottom, v.offsetTop + v.height)] : [b.left, b.top, b.right, b.bottom];
    const mx = (R - l) * more, my = (B - t) * more, x = Math.max(r.left, l - mx), y = Math.max(r.top, t - my), x2 = Math.min(r.right, R + mx), y2 = Math.min(r.bottom, B + my);
    return x2 > x && y2 > y ? { r, d, x: (x - r.left) * d, y: (y - r.top) * d, x2: (x2 - r.left) * d, y2: (y2 - r.top) * d } : null;
  }
  /** The picture the page needs now, or nothing when it has it. */
  function wanted(p) {
    const r = p.el.getBoundingClientRect(), d = dense(), scale = zoom * PX * d, W = p.w * scale, H = p.h * scale, has = p.piece;
    if (!r.width) return null;
    const same = has && Math.abs(has.scale / scale - 1) < 1e-6;
    let a = { x: 0, y: 0, x2: W, y2: H };
    if (W * H > WHOLE_PAGE || Math.max(W, H) > 16000) {
      if (!p.far) return { far: true, scale: Math.min(Math.sqrt(FAR / (p.w * p.h)), 8000 / Math.max(p.w, p.h)) };
      const s = seen(p, 0.1);
      if (!s || same && has.x <= s.x + 1 && has.y <= s.y + 1 && has.x + has.w >= s.x2 - 1 && has.y + has.h >= s.y2 - 1) return null;
      a = seen(p, 0.4);
      if ((a.x2 - a.x) * (a.y2 - a.y) > PIECE) a = seen(p, 0.1);
    } else if (same) return null;
    // The corner of the picture falls exactly on a point of the screen.
    const align = (v, edge) => Math.floor(v + edge * d + 1e-3) - edge * d, x = align(a.x, r.left), y = align(a.y, r.top);
    return { scale, x, y, w: Math.min(16000, Math.ceil(a.x2 - x)), h: Math.min(16000, Math.ceil(a.y2 - y)) };
  }
  let drawing = 0, open = true;
  /** Draws what is missing, beginning with the page looked at; a few at once, and each page one picture after another. */
  function sharpen() {
    if (!open) return;
    // On pages the size of a stamp nobody selects text.
    for (const p of pages) if (p.on && !p.layer && !p.writing && p.w * PX * zoom > 150) { p.writing = true; write(p).finally(() => { p.writing = false; }); }
    for (const p of pages.filter(p => p.on && !p.busy).sort((a, b) => Math.abs(a.n - now) - Math.abs(b.n - now))) {
      if (drawing >= 4) return;
      const part = wanted(p);
      if (!part) continue;
      drawing++; p.busy = true;
      paint(p, part).catch(async e => {
        if (!open) return;
        // A page that the server cannot draw: from now on the browser does it.
        if (e.code === 422 && !source.measure) { const s = source; try { const b = await browserSheets(file, head); if (source === s) source = b; } catch { failed(e); open = false; } return; }
        p.on = false; // no asking in circles; it is tried again when the page comes back to the window
        failed(e);
      }).finally(() => { drawing--; p.busy = false; sharpen(); });
    }
  }
  async function paint(p, part) {
    if (source.measure && !p.known) {
      const is = await source.measure(p.n - 1);
      p.known = true;
      if (Math.abs(is.w - p.w) > 0.01 || Math.abs(is.h - p.h) > 0.01) {
        const w = spot().w;
        Object.assign(p, is); size1(p);
        if (free) box.scrollLeft += (spot().w - w) / 2; // a wider page widens the strip on both sides
        return;
      }
    }
    const far = part.far, x = far ? { scale: part.scale, x: 0, y: 0, w: Math.ceil(p.w * part.scale), h: Math.ceil(p.h * part.scale) } : part;
    x.canvas = await source.picture(p.n - 1, { scale: x.scale, x: x.x, y: x.y, w: x.w, h: x.h });
    if (!p.on || !open) return;
    const whole = !far && x.w >= p.w * x.scale - 2 && x.h >= p.h * x.scale - 2;
    if (far || whole) p.far = x;
    p.piece = far ? p.piece : x;
    lay(x);
    p.ink.replaceChildren(...new Set([p.far, p.piece].filter(Boolean).map(x => x.canvas)), ...p.layer ? [p.layer] : []);
  }

  // ---- text and links ----

  /** Puts invisible text and links over the page, so that it can be selected, searched and clicked. */
  async function write(p) {
    try { p.words ??= await source.words(p.n - 1); } catch (e) { p.words = { text: [], links: [] }; if (e.code !== 422) console.warn(e); }
    if (!p.on || p.layer || !open) return;
    const pen = el("canvas").getContext("2d"), px = n => n * FINE + "px";
    pen.font = "100px sans-serif";
    p.layer = el("div", { class: "words" }, ...p.words.text.flatMap(r => {
      const s = el("span", {}, r.t), wide = pen.measureText(r.t).width * r.h / 100;
      Object.assign(s.style, { left: px(r.x), top: px(r.y - r.h * 0.8), fontSize: px(r.h), transform: `rotate(${r.a}rad) scaleX(${wide > 0 && r.w > 0 ? r.w / wide : 1})` });
      return [s, el("br")];
    }), ...p.words.links.map(({ at, to }) => {
      const url = to.url && outside(to.url);
      if (to.url && !url) return null;
      const l = url ? el("a", { href: url, target: "_blank", rel: "noopener noreferrer", title: url }) : el("button", { type: "button", "aria-label": T("Go to a place in the document"), onclick: () => jump(to).catch(failed) });
      l.classList.add("spot");
      Object.assign(l.style, { left: px(at[0]), top: px(at[1]), width: px(at[2]), height: px(at[3]) });
      return l;
    }).filter(Boolean));
    mark(p);
    size1(p);
    p.ink.append(p.layer);
  }
  async function jump(to) {
    const n = to.dest === undefined ? to.page : await source.place?.(to.dest);
    if (n != null) go(n + 1);
  }
  const plain = s => s.toLowerCase().replace(/\s+/g, " ");
  function mark(p) {
    p.layer?.querySelectorAll("span").forEach(s => s.classList.toggle("hit", !!query && plain(s.textContent).includes(query)));
  }
  async function search(back) {
    const q = plain(find.value.trim()), again = q === query;
    query = q;
    pages.forEach(mark);
    if (!q) return;
    const n = await source.find(q, (now - 1 + (again ? back ? -1 : 1 : 0) + pages.length) % pages.length, back);
    if (n === null) toast(T("The document does not contain this.")); else go(n + 1);
  }
  const near = new IntersectionObserver(list => {
    for (const x of list) {
      const p = pages[x.target.dataset.n - 1];
      if (x.isIntersecting) { if (!p.on) show(p); } else if (p.on) hide(p);
    }
  }, { root: box, rootMargin: "900px 0px" });
  let soon = 0;
  const moved = () => { soon ||= requestAnimationFrame(() => { soon = 0; sharpen(); }); };
  box.addEventListener("scroll", () => {
    moved();
    if (layout.value === "single") return;
    const at = box.getBoundingClientRect().top + box.clientHeight / 3;
    let p = null;
    for (const q of pages) { const r = q.el.getBoundingClientRect(); if (r.height) { p = q; if (r.bottom > at) break; } }
    if (!p || p.n === now) return;
    now = p.n;
    if (document.activeElement !== count) count.value = now;
    if (kept && kept !== now) {
      // The next pages take their places while this one stays where it is.
      const was = p.el.getBoundingClientRect().top;
      held = now; few();
      const s = spot();
      place(s.x, s.y + was - p.el.getBoundingClientRect().top);
    }
  }, { passive: true });
  view.ready = () => {
    visualViewport?.addEventListener("resize", moved);
    visualViewport?.addEventListener("scroll", moved);
    closeDoc = () => { open = false; near.disconnect(); clearTimeout(later); visualViewport?.removeEventListener("resize", moved); visualViewport?.removeEventListener("scroll", moved); view.unwatch(); source.close(); };
    view.watch();
    view.fit();
    arrange();
    box.focus({ preventScroll: true });
  };
  return view;
}

// ---- shared by Office documents ----

/** A file in memory that is read the same way as one from the server. */
class Loaded {
  constructor(bytes) { this.bytes = bytes; this.size = bytes.length; }
  async all(from, len) { return this.bytes.slice(from, from + len); }
}

const kids = (n, name) => n ? [...n.children].filter(c => c.localName === name) : [];
/** The first descendant along a path of names. */
const kid = (n, ...path) => path.reduce((a, name) => a && [...a.children].find(c => c.localName === name), n) || null;
/** An attribute regardless of its prefix, e.g. `r:id`. */
const attr = (n, name) => n ? n.getAttribute(name) ?? [...n.attributes].find(a => a.localName === name)?.value ?? null : null;
/** The number of the relationship `r:id`; a plain `id` next to it is something else. */
const relId = n => [...n.attributes].find(a => a.localName === "id" && a.prefix)?.value;
const IMAGES = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", bmp: "image/bmp", webp: "image/webp", svg: "image/svg+xml" };

/** Parts of a document: XML, the relationships between them, and images. */
class Pack {
  constructor(file, items) { this.file = file; this.items = new Map(items.map(x => [x.name.toLowerCase(), x])); this.cache = new Map(); this.urls = []; }
  keep(key, make) { if (!this.cache.has(key)) this.cache.set(key, make()); return this.cache.get(key); }
  has(path) { return this.items.has(path.toLowerCase()); }
  bytes(path) { return zipRead(this.file, this.items.get(path.toLowerCase()), DOC_MAX); }
  xml(path) {
    return this.keep(path, async () => {
      if (!path || !this.has(path)) return null;
      const d = new DOMParser().parseFromString(new TextDecoder().decode(await this.bytes(path)), "text/xml");
      if (d.getElementsByTagName("parsererror").length) throw new Error(T("This document is damaged."));
      return d.documentElement;
    });
  }
  /** Relationships: id → { path, type }. */
  rels(path) {
    return this.keep("rels " + path, async () => {
      const cut = path.lastIndexOf("/") + 1, x = await this.xml(path.slice(0, cut) + "_rels/" + path.slice(cut) + ".rels"), out = new Map();
      for (const r of kids(x, "Relationship")) {
        const to = r.getAttribute("Target") || "", parts = to.startsWith("/") ? [] : path.slice(0, cut).split("/").filter(Boolean);
        if (r.getAttribute("TargetMode") === "External") { out.set(r.getAttribute("Id"), { url: to, type: "" }); continue; }
        for (const p of to.split("/")) if (p === "..") parts.pop(); else if (p && p !== ".") parts.push(p);
        out.set(r.getAttribute("Id"), { path: parts.join("/"), type: (r.getAttribute("Type") || "").split("/").at(-1) });
      }
      return out;
    });
  }
  async related(path, type) { return [...(await this.rels(path)).values()].find(r => r.type === type)?.path || ""; }
  /** The address of an image, or `null` when the browser does not know its format. */
  image(path) {
    return this.keep("img " + path, async () => {
      const type = IMAGES[path.split(".").at(-1).toLowerCase()];
      if (!type || !this.has(path)) return null;
      const u = URL.createObjectURL(new Blob([await this.bytes(path)], { type }));
      this.urls.push(u);
      return u;
    });
  }
  close() { this.urls.forEach(u => URL.revokeObjectURL(u)); }
}

const hex2 = n => Math.round(Math.min(255, Math.max(0, n))).toString(16).padStart(2, "0");
/** Changes the lightness of a colour `rrggbb` (HSL) the way Office does. */
function shade(rgb, change) {
  const c = [0, 2, 4].map(i => parseInt(rgb.slice(i, i + 2), 16) / 255), hi = Math.max(...c), lo = Math.min(...c), l = (hi + lo) / 2, d = hi - lo;
  const s = d ? d / (1 - Math.abs(2 * l - 1)) : 0, h = !d ? 0 : hi === c[0] ? ((c[1] - c[2]) / d + 6) % 6 : hi === c[1] ? (c[2] - c[0]) / d + 2 : (c[0] - c[1]) / d + 4;
  const nl = Math.min(1, Math.max(0, change(l))), a = s * Math.min(nl, 1 - nl);
  return [0, 8, 4].map(n => { const k = (n + h * 2) % 12; return hex2(255 * (nl - a * Math.max(-1, Math.min(k - 3, 9 - k, 1)))); }).join("");
}
/** Theme colours: name → `rrggbb`. */
function themeColors(x) {
  const out = {};
  for (const c of kid(x, "themeElements", "clrScheme")?.children || []) out[c.localName] = (c.firstElementChild?.getAttribute("lastClr") || c.firstElementChild?.getAttribute("val") || "000000").toLowerCase();
  return out;
}

async function officeView(file, name, line, plain) {
  if (file.size > DOC_MAX) throw new Error(T("This document is too large to show here. Download it."));
  const data = await file.all(0, file.size), local = new Loaded(data);
  if (wordName(name)) return wordView(data, line, plain);
  const pack = new Pack(local, await zipList(local));
  return sheetName(name) ? sheetsView(pack, line) : slidesView(pack, line);
}

/** A view with ready content `inner`, zoomed as a whole. */
function pageView(line, inner, { kind, tools, natural, closed }) {
  const view = viewer(line, { kind, tools, scaled: z => { inner.style.zoom = z; }, fit: () => { const w = natural?.(); return w ? Math.min(1, (view.box.clientWidth - 16) / w) : 1; } });
  view.box.append(inner);
  view.ready = () => { closeDoc = () => { view.unwatch(); closed?.(); }; view.watch(); view.fit(); view.box.focus({ preventScroll: true }); };
  return view;
}

// ---- Word ----

async function wordView(data, line, plain) {
  await script("/docx/jszip.js");
  await script("/docx/docx-preview.js");
  const urls = [];
  // The panel's policy does not let in styles written in attributes, so we create the elements ourselves.
  const make = e => {
    if (typeof e === "string") return document.createTextNode(e);
    if (e instanceof Node) return e;
    const { ns, tagName, className, style, children, ...props } = e;
    if (tagName === "#comment") return document.createComment("");
    const n = tagName === "#fragment" ? document.createDocumentFragment() : ns ? document.createElementNS(ns, tagName) : document.createElement(/^(script|iframe|object|embed|link|base|form)$/i.test(tagName) ? "span" : tagName);
    if (className) n.setAttribute("class", className);
    if (typeof style === "string") n.style.cssText = style; else if (style) for (const [k, v] of Object.entries(style)) if (v) k.includes("-") ? n.style.setProperty(k, v) : n.style[k] = v;
    for (const [k, v] of Object.entries(props)) {
      if (v === undefined || /^(on|innerHTML|outerHTML|srcdoc)/i.test(k)) continue;
      if (k === "href") { const u = String(v).startsWith("#") ? v : outside(v); if (u) n.setAttribute("href", u); } else n[k] = v;
    }
    children?.forEach(c => n.append(make(c)));
    return n;
  };
  let nodes;
  try {
    const o = { h: make, ignoreFonts: true, renderAltChunks: false, className: "docx", ignoreLastRenderedPageBreak: false };
    nodes = await docx.renderDocument(await docx.parseAsync(data, o), o);
  } catch { throw new Error(T("This document could not be read. It may be damaged or protected with a password.")); }
  const host = el("div", { class: "letter" }), root = host.attachShadow({ mode: "open" }), css = new CSSStyleSheet();
  css.replaceSync(nodes.filter(n => n.nodeName === "STYLE").map(n => n.textContent).join("\n") + "\n:host { display: block; width: max-content; margin: 0 auto; font: 400 11pt/normal Calibri, Carlito, Arial, sans-serif; color: #000; text-align: left; } .docx-wrapper { background: none !important; padding: 8px 0 !important; align-items: center; } .docx-wrapper > section.docx { box-shadow: 0 1px 6px #0006 !important; margin-bottom: 14px !important; color: #000; } a[href] { color: #0563c1 !important; text-decoration: underline !important; }");
  // List numbers stand outside the text, so they need to get the document's font separately.
  for (const r of [...css.cssRules]) if (r.selectorText === ".docx span" && r.style.fontSize) css.insertRule(".docx p { font-size: " + r.style.fontSize + "; font-family: " + (r.style.fontFamily || "inherit") + "; }", css.cssRules.length);
  root.adoptedStyleSheets = [css];
  root.append(...nodes.filter(n => n.nodeName !== "STYLE"));
  root.querySelectorAll("img").forEach(i => i.src.startsWith("blob:") && urls.push(i.src));
  root.querySelectorAll("a[href]").forEach(a => { if (!a.getAttribute("href").startsWith("#")) { a.target = "_blank"; a.rel = "noopener noreferrer"; } });
  // A link to a bookmark must not change the panel's address.
  root.addEventListener("click", e => {
    const to = e.target.closest?.("a[href^='#']")?.getAttribute("href").slice(1);
    if (to === undefined) return;
    e.preventDefault();
    root.getElementById(to)?.scrollIntoView({ block: "start" });
  });
  return pageView(line, host, { kind: "word-box", tools: [plain && action(T("Text only"), "tool", plain)], natural: () => Math.max(...[...root.querySelectorAll("section.docx")].map(s => s.offsetWidth), 0), closed: () => urls.forEach(u => URL.revokeObjectURL(u)) });
}

// ---- spreadsheets ----

const PALETTE = "000000 ffffff ff0000 00ff00 0000ff ffff00 ff00ff 00ffff 000000 ffffff ff0000 00ff00 0000ff ffff00 ff00ff 00ffff 800000 008000 000080 808000 800080 008080 c0c0c0 808080 9999ff 993366 ffffcc ccffff 660066 ff8080 0066cc ccccff 000080 ff00ff ffff00 00ffff 800080 800000 008080 0000ff 00ccff ccffff ccffcc ffff99 99ccff ff99cc cc99ff ffcc99 3366ff 33cccc 99cc00 ffcc00 ff9900 ff6600 666699 969696 003366 339966 003300 333300 993300 993366 333399 333333".split(" ");
/** Formats that Excel shows according to the settings of the computer. */
const MONEY = LANG === "pl" ? " zł" : "", SHORT_DATE = new Intl.DateTimeFormat(LOCALE, { day: "2-digit", month: "2-digit", year: "numeric" }).formatToParts(0).map(p => ({ day: "dd", month: "mm", year: "yyyy" }[p.type] || p.value)).join("");
const FORMATS = { 1: "0", 2: "0.00", 3: "#,##0", 4: "#,##0.00", 5: "#,##0" + MONEY, 6: "#,##0" + MONEY, 7: "#,##0.00" + MONEY, 8: "#,##0.00" + MONEY, 9: "0%", 10: "0.00%", 11: "0.00E+00", 12: "# ?/?", 13: "# ??/??", 14: SHORT_DATE, 15: "d-mmm-yy", 16: "d-mmm", 17: "mmm-yy", 18: "h:mm AM/PM", 19: "h:mm:ss AM/PM", 20: "h:mm", 21: "h:mm:ss", 22: SHORT_DATE + " h:mm", 37: "#,##0", 38: "#,##0", 39: "#,##0.00", 40: "#,##0.00", 41: "#,##0", 42: "#,##0" + MONEY, 43: "#,##0.00", 44: "#,##0.00" + MONEY, 45: "mm:ss", 46: "[h]:mm:ss", 47: "mm:ss", 48: "0.0E+0", 49: "@" };
const part = (type, options, d) => new Intl.DateTimeFormat(LOCALE, { timeZone: "UTC", ...options }).formatToParts(d).find(p => p.type === type)?.value || "";
/** Names of months and days in the language of the panel. Some languages have another form of the month next to a day. */
const MONTHS = Array.from({ length: 12 }, (_, i) => part("month", { month: "long" }, Date.UTC(2023, i, 1))), OF_MONTH = MONTHS.map((_, i) => part("month", { day: "numeric", month: "long" }, Date.UTC(2023, i, 1))), WEEK = Array.from({ length: 7 }, (_, i) => part("weekday", { weekday: "long" }, Date.UTC(2023, 0, i + 1)));
const general = v => { const a = Math.abs(v); return (a && (a < 1e-9 || a >= 1e15) ? v.toExponential(5).replace(/\.?0+e/, "e").toUpperCase() : String(Number(v.toPrecision(11)))).replace(".", COMMA); };

/** A number in the form given to it by an Excel cell format. */
function formatted(v, code, old1904) {
  if (!code || /^general$/i.test(code)) return general(v);
  const parts = code.match(/(?:"[^"]*"|\\.|\[[^\]]*\]|[^;"\\[])+/g) || [code];
  let f = parts[0];
  if (v < 0 && parts[1]) { f = parts[1]; v = -v; } else if (v === 0 && parts[2]) f = parts[2];
  if (/^general$/i.test(f.trim())) return general(v);
  const bare = f.replace(/"[^"]*"|\\.|_.|\*.|\[(?!h+\]|m+\]|s+\])[^\]]*\]/gi, "");
  if (/[ymdhs]/i.test(bare)) return formattedDate(v, f, old1904);
  // Texts stay, and the rest is replaced with a single number.
  const t = [], hole = f.replace(/\[\$([^\]-]*)[^\]]*\]/g, '"$1"').replace(/\[[^\]]*\]/g, "").replace(/"([^"]*)"|\\(.)|_.|\*./g, (m, a, b) => { if (a === undefined && b === undefined) return ""; t.push(a ?? b); return "\u0001"; });
  const m = hole.match(/[#0? ]*[#0?]\s*\/\s*[?\d]+|[#0?][#0?,. ]*(?:E[+-]?0+)?/i);
  const fill = s => s.replace(/\u0001/g, () => t.shift());
  if (!m) return fill(hole.replace("@", general(v)));
  let num = m[0].trimEnd(), n = v * (hole.includes("%") ? 100 : 1);
  if (/\//.test(num)) {
    const whole = Math.trunc(n), rest = Math.abs(n - whole), top = 10 ** (num.split("/")[1].trim().length) - 1;
    let best = [0, 1];
    for (let d = 1; d <= Math.min(top, 99); d++) { const a = Math.round(rest * d); if (Math.abs(rest - a / d) < Math.abs(rest - best[0] / best[1]) - 1e-9) best = [a, d]; }
    num = (whole || !best[0] ? whole + " " : "") + (best[0] ? best.join("/") : "");
  } else {
    const [body, exp] = num.split(/e/i), scale = body.match(/,+$/)?.[0].length || 0, dot = body.indexOf(".");
    n /= 1000 ** scale;
    const after = dot < 0 ? "" : body.slice(dot + 1).replace(/[^#0?]/g, ""), min = (after.match(/^.*0/)?.[0] || "").length, before = (dot < 0 ? body : body.slice(0, dot)).replace(/[^0]/g, "").length;
    if (exp !== undefined) {
      const [a, b] = n.toExponential(after.length).split("e");
      num = a.replace(".", COMMA) + "E" + (b[0] === "-" ? "-" : "+") + b.slice(1).padStart(exp.replace(/\D/g, "").length, "0");
    } else {
      let [a, b = ""] = Math.abs(n).toFixed(Math.min(after.length, 20)).split(".");
      while (b.length > min && b.endsWith("0")) b = b.slice(0, -1);
      if (a === "0" && !before) a = b ? "" : before === 0 && !b ? "" : a;
      a = a.padStart(before, "0");
      if (/,(?!,*$)/.test(body.replace(/\..*/, ""))) a = a.replace(/\B(?=(\d{3})+$)/g, THOUSANDS);
      num = (n < 0 && (Number(a.replace(/\D/g, "")) || Number(b)) ? "-" : "") + a + (b ? COMMA + b : "");
    }
  }
  const [x, y] = [hole.slice(0, m.index), hole.slice(m.index + m[0].trimEnd().length)];
  return fill(x) + num + fill(y);
}
function formattedDate(v, f, old1904) {
  // Excel counts days from 1900 and has a February 29 there that never existed.
  const days = v + (old1904 ? 1462 : v < 60 ? 1 : 0), ms = Math.round(days * 86400) * 1000, d = new Date(Date.UTC(1899, 11, 30) + ms), pm = /am\/pm|a\/p/i.test(f);
  const two = n => String(n).padStart(2, "0"), list = f.match(/"[^"]*"|\\.|\[[^\]]*\]|am\/pm|a\/p|y+|m+|d+|h+|s+(?:\.0+)?|_.|\*.|./gi) || [];
  let last = "";
  return list.map((t, i) => {
    const c = t[0].toLowerCase(), n = t.length;
    if (t[0] === '"') return t.slice(1, -1);
    if (t[0] === "\\") return t[1];
    if (/^\[h+\]$/i.test(t)) { last = "h"; return Math.floor(v * 24 + 1e-9); }
    if (/^\[m+\]$/i.test(t)) return Math.floor(v * 1440 + 1e-9);
    if (/^\[s+\]$/i.test(t)) return Math.round(v * 86400);
    if (t[0] === "[" || t[0] === "_" || t[0] === "*") return "";
    if (/^a(m\/pm|\/p)$/i.test(t)) return d.getUTCHours() < 12 ? "AM" : "PM";
    if (c === "y") return n > 2 ? d.getUTCFullYear() : two(d.getUTCFullYear() % 100);
    if (c === "d") return n === 1 ? d.getUTCDate() : n === 2 ? two(d.getUTCDate()) : n === 3 ? WEEK[d.getUTCDay()].slice(0, 3) : WEEK[d.getUTCDay()];
    if (c === "h") { last = "h"; const h = pm ? d.getUTCHours() % 12 || 12 : d.getUTCHours(); return n > 1 ? two(h) : h; }
    if (c === "s") { last = "s"; return n > 1 ? two(d.getUTCSeconds()) : d.getUTCSeconds(); }
    if (c === "m") {
      // "m" after an hour or before seconds means minutes.
      const next = list.slice(i + 1).find(x => /^\[?[hsdmy]/i.test(x));
      if (last === "h" || /^\[?s/i.test(next || "")) { last = ""; return n > 1 ? two(d.getUTCMinutes()) : d.getUTCMinutes(); }
      return n === 1 ? d.getUTCMonth() + 1 : n === 2 ? two(d.getUTCMonth() + 1) : n === 3 ? MONTHS[d.getUTCMonth()].slice(0, 3) : (list.some(x => /^d{1,2}$/i.test(x)) ? OF_MONTH : MONTHS)[d.getUTCMonth()];
    }
    return t;
  }).join("");
}

const letters = n => { let s = ""; for (n++; n > 0; n = Math.floor((n - 1) / 26)) s = String.fromCharCode(65 + (n - 1) % 26) + s; return s; };
/** `B12` → [column, row] from zero. */
function cellAt(ref) {
  const m = /^\$?([A-Z]+)\$?(\d+)$/i.exec(ref || "");
  return m ? [[...m[1].toUpperCase()].reduce((a, c) => a * 26 + c.charCodeAt(0) - 64, 0) - 1, m[2] - 1] : null;
}

/** A workbook as a list of sheets; each is loaded only when chosen. */
async function workbook(pack) {
  if (pack.has("content.xml")) return openSheets(await pack.xml("content.xml"));
  const main = [...(await pack.rels("")).values()].find(r => r.type === "officeDocument")?.path || "xl/workbook.xml", wb = await pack.xml(main), rels = await pack.rels(main);
  if (!wb) throw new Error(T("This spreadsheet could not be read. It may be protected with a password."));
  const [strings, styles, themeX] = await Promise.all(["sharedStrings", "styles", "theme"].map(async t => pack.xml(await pack.related(main, t))));
  const rich = n => n ? n.localName === "t" ? n.textContent : [...n.children].filter(c => c.localName !== "rPh").map(rich).join("") : "";
  const shared = kids(strings, "si").map(rich), theme = themeColors(themeX), order1 = ["lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"];
  const own = kids(kid(styles, "colors", "indexedColors"), "rgbColor").map(c => c.getAttribute("rgb").slice(-6)), date1904 = /^(1|true)$/.test(kid(wb, "workbookPr")?.getAttribute("date1904") || "");
  const color = c => {
    if (!c) return null;
    const i = c.getAttribute("indexed"), tint = Number(c.getAttribute("tint") || 0);
    let v = c.getAttribute("rgb")?.slice(-6) ?? (c.hasAttribute("theme") ? theme[order1[c.getAttribute("theme")]] : i !== null && Number(i) < 64 ? own[i] || PALETTE[i] : null);
    if (v && tint) v = shade(v, l => tint < 0 ? l * (1 + tint) : l * (1 - tint) + tint);
    return v && "#" + v;
  };
  const codes = { ...FORMATS };
  kids(kid(styles, "numFmts"), "numFmt").forEach(n => { codes[n.getAttribute("numFmtId")] = n.getAttribute("formatCode"); });
  const fonts = kids(kid(styles, "fonts"), "font").map(f => {
    const on = n => { const k = kid(f, n); return k && !/^(0|false|none)$/.test(k.getAttribute("val") || ""); };
    return { fontWeight: on("b") ? "700" : "", fontStyle: on("i") ? "italic" : "", textDecoration: [on("u") && "underline", on("strike") && "line-through"].filter(Boolean).join(" "), color: color(kid(f, "color")) || "", fontSize: (kid(f, "sz")?.getAttribute("val") || 11) + "pt", fontFamily: JSON.stringify(kid(f, "name")?.getAttribute("val") || "Calibri") + ", Carlito, sans-serif" };
  });
  const fills = kids(kid(styles, "fills"), "fill").map(f => { const p = kid(f, "patternFill"), g = kid(f, "gradientFill", "stop", "color"); return { background: (g ? color(g) : p && !["none", null].includes(p.getAttribute("patternType")) ? color(kid(p, "fgColor")) || "" : "") || "" }; });
  const WIDTHS = { hair: "1px dotted", dotted: "1px dotted", dashed: "1px dashed", medium: "2px solid", mediumDashed: "2px dashed", thick: "3px solid", double: "3px double" };
  const borders = kids(kid(styles, "borders"), "border").map(b => Object.fromEntries(["Left", "Right", "Top", "Bottom"].map(s => { const x = kid(b, s.toLowerCase()), t = x?.getAttribute("style"); return ["border" + s, t && t !== "none" ? (WIDTHS[t] || "1px solid") + " " + (color(kid(x, "color")) || "#000") : ""]; })));
  const looks = kids(kid(styles, "cellXfs"), "xf").map(x => {
    const a = kid(x, "alignment"), h = a?.getAttribute("horizontal"), v = a?.getAttribute("vertical"), css = { ...fonts[x.getAttribute("fontId")], ...fills[x.getAttribute("fillId")], ...borders[x.getAttribute("borderId")] };
    if (h && h !== "general") css.textAlign = { centerContinuous: "center", distributed: "justify", fill: "left" }[h] || h;
    css.verticalAlign = { top: "top", center: "middle" }[v] || "bottom";
    if (/^(1|true)$/.test(a?.getAttribute("wrapText") || "")) { css.whiteSpace = "pre-wrap"; css.overflowWrap = "anywhere"; }
    if (Number(a?.getAttribute("indent"))) css.paddingLeft = Number(a.getAttribute("indent")) * 9 + 3 + "px";
    return { css: Object.entries(css).filter(e => e[1]), code: codes[x.getAttribute("numFmtId")] };
  });
  return kids(kid(wb, "sheets"), "sheet").filter(s => !/hidden/i.test(s.getAttribute("state") || "")).map(s => ({
    name: s.getAttribute("name"),
    async load() {
      const x = await pack.xml(rels.get(relId(s))?.path || "");
      if (!x || !kid(x, "sheetData")) return { rows: [], widths: [], merges: [], note: T("This sheet contains only a chart, which cannot be shown here.") };
      const widths = [], base1 = Number(kid(x, "sheetFormatPr")?.getAttribute("defaultColWidth")) || 8.43;
      kids(kid(x, "cols"), "col").forEach(c => { for (let i = c.getAttribute("min") - 1; i < Math.min(c.getAttribute("max"), 400); i++) widths[i] = /^(1|true)$/.test(c.getAttribute("hidden") || "") ? 0 : Math.round((Number(c.getAttribute("width")) || base1) * 7 + 5); });
      const rows = [];
      let at = -1;
      for (const r of kid(x, "sheetData").children) {
        at = r.hasAttribute("r") ? r.getAttribute("r") - 1 : at + 1;
        const row = { cells: new Map(), height: Number(r.getAttribute("ht")) * 96 / 72 || 0, hidden: /^(1|true)$/.test(r.getAttribute("hidden") || "") };
        let col = -1;
        for (const c of r.children) {
          col = cellAt(c.getAttribute("r"))?.[0] ?? col + 1;
          const t = c.getAttribute("t"), v = kid(c, "v")?.textContent, look = looks[c.getAttribute("s") || 0];
          let text = "", right = false;
          if (t === "s") text = shared[v] ?? ""; else if (t === "inlineStr") text = rich(kid(c, "is")); else if (t === "b") text = v === "1" ? T("TRUE") : T("FALSE"); else if (v !== undefined) {
            const n = Number(v);
            if (t === "str" || t === "e" || t === "d" || Number.isNaN(n)) text = v; else { text = formatted(n, look?.code, date1904); right = true; }
          }
          row.cells.set(col, { text, css: look?.css, center: t === "b" || t === "e", right });
        }
        rows[at] = row;
      }
      const merges = kids(kid(x, "mergeCells"), "mergeCell").map(m => m.getAttribute("ref").split(":").map(cellAt)).filter(m => m[0] && m[1]);
      return { rows, widths, merges, base: Math.round(base1 * 7 + 5), grid: kid(x, "sheetViews", "sheetView")?.getAttribute("showGridLines") !== "0", note: kid(x, "drawing") ? T("This sheet also has charts or images that are not visible here.") : "" };
    },
  }));
}

/** LibreOffice spreadsheets: values in the form in which the program saved them. */
function openSheets(x) {
  return kids(kid(x, "body", "spreadsheet"), "table").map(t => ({
    name: attr(t, "name"),
    async load() {
      const rows = [], merges = [];
      let at = 0;
      const walk = n => {
        for (const r of n.children) {
          if (/^table-(header-rows|row-group|rows)$/.test(r.localName)) { walk(r); continue; }
          if (r.localName !== "table-row") continue;
          const times = Number(attr(r, "number-rows-repeated") || 1), cells = new Map();
          let col = 0;
          for (const c of r.children) {
            const again = Number(attr(c, "number-columns-repeated") || 1), text = kids(c, "p").map(p => p.textContent).join("\n");
            if (text) for (let i = 0; i < Math.min(again, 400); i++) cells.set(col + i, { text, right: /^(float|currency|percentage|date|time)$/.test(attr(c, "value-type") || "") });
            const [w, h] = [Number(attr(c, "number-columns-spanned") || 1), Number(attr(c, "number-rows-spanned") || 1)];
            if (w * h > 1) merges.push([[col, at], [col + w - 1, at + h - 1]]);
            col += again;
          }
          if (cells.size) for (let i = 0; i < Math.min(times, 1000); i++) rows[at + i] = { cells, height: 0 };
          at += times;
        }
      };
      walk(t);
      return { rows, widths: [], merges, base: 90, grid: true };
    },
  }));
}

async function sheetsView(pack, line) {
  const book = await workbook(pack), table = el("table", { class: "cells" }), body = el("div", { class: "book" }, table), info = el("p", { class: "soft small note" });
  const tabs = el("div", { class: "strip tabs-strip", role: "tablist" });
  let turn1 = 0;
  if (!book.length) throw new Error(T("There are no sheets in this file."));
  async function show(i) {
    const mine = ++turn1, s = await book[i].load();
    if (mine !== turn1) return;
    [...tabs.children].forEach((b, n) => b.setAttribute("aria-selected", n === i));
    const cols = Math.min(400, Math.max(6, ...Array.from(s.rows, r => r ? Math.max(-1, ...r.cells.keys()) + 1 : 0), ...s.merges.map(m => Math.min(m[1][0] + 1, 400))));
    const width = c => s.widths[c] ?? s.base ?? 64, covered = new Map();
    for (const [[a, b], [c, d]] of s.merges) if ((c - a + 1) * (d - b + 1) < 20000) for (let y = b; y <= d; y++) for (let x = a; x <= c; x++) covered.set(y + ":" + x, y === b && x === a ? [c - a + 1, d - b + 1] : null);
    const wide = 46 + Array.from({ length: cols }, (_, c) => width(c)).reduce((a, b) => a + b, 0);
    table.style.width = wide + "px";
    table.classList.toggle("grid", s.grid !== false);
    const col = w => { const c = el("col"); c.style.width = w + "px"; return c; }, rows = el("tbody");
    table.replaceChildren(el("colgroup", {}, col(46), Array.from({ length: cols }, (_, c) => col(width(c)))), el("thead", {}, el("tr", {}, el("th"), Array.from({ length: cols }, (_, c) => el("th", {}, width(c) ? letters(c) : "")))), rows);
    let n = 0;
    const more = el("button", { type: "button", class: "quiet", onclick: () => add() }, T("Show more rows"));
    function add() {
      const end = Math.min(s.rows.length, n + 1000), out = [];
      for (; n < end; n++) {
        const r = s.rows[n], tr = el("tr", {}, el("th", {}, n + 1));
        if (r?.hidden) continue;
        if (r?.height) tr.style.height = r.height + "px";
        for (let c = 0; c < cols; c++) {
          const span = covered.get(n + ":" + c);
          if (span === null) continue;
          const v = r?.cells.get(c), td = el("td", { class: v?.right ? "num" : v?.center ? "mid" : null, colspan: span?.[0] > 1 ? span[0] : null, rowspan: span?.[1] > 1 ? Math.min(span[1], end - n) : null }, v?.text ?? "");
          v?.css?.forEach(([k, x]) => { td.style[k] = x; });
          // A long text spills over the empty cells next to it, like in Excel.
          if (v?.text.length > 5 && !v.right && !v.center && !span && !td.style.whiteSpace && /^(left|)$/.test(td.style.textAlign)) {
            let room = width(c), next = c + 1;
            while (next < cols && !r.cells.get(next)?.text && covered.get(n + ":" + next) === undefined) room += width(next++);
            if (next > c + 1) { const long1 = el("span", {}, v.text); long1.style.width = room - 6 + "px"; td.replaceChildren(long1); td.classList.add("over"); }
          }
          tr.append(td);
        }
        out.push(tr);
      }
      rows.append(...out);
      more.hidden = n >= s.rows.length;
    }
    add();
    info.textContent = s.note || (s.rows.length ? "" : T("This sheet is empty."));
    body.replaceChildren(info, table, more);
    info.hidden = !info.textContent;
    view.box.scrollTo(0, 0);
  }
  tabs.append(...book.map((s, i) => el("button", { type: "button", class: "tool", role: "tab", onclick: () => show(i).catch(failed) }, s.name)));
  const view = pageView(line, body, { kind: "sheets", closed: () => pack.close() });
  view[1].append(tabs);
  await show(0);
  return view;
}

// ---- presentations ----

const EMU = 9525;
/** Polygons of the most common shapes in percent of the box. */
const POLYGONS = { triangle: "50% 0,100% 100%,0 100%", rtTriangle: "0 0,100% 100%,0 100%", diamond: "50% 0,100% 50%,50% 100%,0 50%", parallelogram: "25% 0,100% 0,75% 100%,0 100%", trapezoid: "25% 0,75% 0,100% 100%,0 100%", hexagon: "25% 0,75% 0,100% 50%,75% 100%,25% 100%,0 50%", pentagon: "50% 0,100% 38%,81% 100%,19% 100%,0 38%", octagon: "29% 0,71% 0,100% 29%,100% 71%,71% 100%,29% 100%,0 71%,0 29%", homePlate: "0 0,75% 0,100% 50%,75% 100%,0 100%", chevron: "0 0,75% 0,100% 50%,75% 100%,0 100%,25% 50%", rightArrow: "0 25%,60% 25%,60% 0,100% 50%,60% 100%,60% 75%,0 75%", leftArrow: "100% 25%,40% 25%,40% 0,0 50%,40% 100%,40% 75%,100% 75%", downArrow: "25% 0,75% 0,75% 60%,100% 60%,50% 100%,0 60%,25% 60%", upArrow: "25% 100%,75% 100%,75% 40%,100% 40%,50% 0,0 40%,25% 40%", star5: "50% 0,61% 35%,98% 35%,68% 57%,79% 91%,50% 70%,21% 91%,32% 57%,2% 35%,39% 35%", plus: "33% 0,67% 0,67% 33%,100% 33%,100% 67%,67% 67%,67% 100%,33% 100%,33% 67%,0 67%,0 33%,33% 33%" };

async function slidesView(pack, line) {
  const main = [...(await pack.rels("")).values()].find(r => r.type === "officeDocument")?.path || "ppt/presentation.xml", pres = await pack.xml(main), rels = await pack.rels(main);
  if (!pres) throw new Error(T("This presentation could not be read. It may be protected with a password."));
  const sz = kid(pres, "sldSz"), W = Number(sz?.getAttribute("cx") || 12192000) / EMU, H = Number(sz?.getAttribute("cy") || 6858000) / EMU;
  const list = kids(kid(pres, "sldIdLst"), "sldId").map(s => rels.get(relId(s))?.path).filter(Boolean);
  if (!list.length) throw new Error(T("This presentation has no slides."));
  const deck = el("div", { class: "deck" }), pages = list.map((path, i) => {
    const s = el("div", { class: "slide", "data-n": i, "aria-label": T("Slide {}", (i + 1)) });
    s.style.width = W + "px";
    s.style.height = H + "px";
    return s;
  });
  deck.append(...pages);
  const near = new IntersectionObserver(seen => {
    for (const x of seen) if (x.isIntersecting) {
      near.unobserve(x.target);
      slide(pack, list[x.target.dataset.n], pres).then(n => x.target.append(...n), () => x.target.append(el("p", { class: "lost" }, T("This slide could not be shown."))));
    }
  }, { rootMargin: "1500px 0px" });
  const view = pageView(line, deck, { kind: "slides", natural: () => W, tools: [el("span", { class: "soft small" }, Tn("{} slide|{} slides", list.length))], closed: () => { near.disconnect(); pack.close(); } }), ready = view.ready;
  view.ready = () => { ready(); pages.forEach(p => near.observe(p)); };
  return view;
}

async function slide(pack, path, pres) {
  const layoutPath = await pack.related(path, "slideLayout"), masterPath = await pack.related(layoutPath, "slideMaster"), themePath = await pack.related(masterPath, "theme");
  const [own, layout, master, themeX] = await Promise.all([path, layoutPath, masterPath, themePath].map(p => pack.xml(p)));
  const theme = themeColors(themeX), map = kid(own, "clrMapOvr", "overrideClrMapping") || kid(layout, "clrMapOvr", "overrideClrMapping") || kid(master, "clrMap");
  const major = kid(themeX, "themeElements", "fontScheme", "majorFont", "latin")?.getAttribute("typeface"), minor = kid(themeX, "themeElements", "fontScheme", "minorFont", "latin")?.getAttribute("typeface");
  const face1 = f => { const n = f === "+mj-lt" ? major : f === "+mn-lt" || !f ? minor : f; return JSON.stringify(n || "Calibri") + ", Carlito, Arial, sans-serif"; };

  /** A colour from an element containing srgbClr, schemeClr etc. `ph` replaces the colour "phClr" from the theme style. */
  const color = (n, ph) => {
    const c = n && [...n.children].find(x => /Clr$/.test(x.localName));
    if (!c) return null;
    const val = c.getAttribute("val");
    let v = c.localName === "srgbClr" ? val.toLowerCase() : c.localName === "sysClr" ? c.getAttribute("lastClr") || "000000" : c.localName === "schemeClr" ? val === "phClr" ? ph?.slice(1, 7) || "000000" : theme[map?.getAttribute(val) || val] || "000000"
      : c.localName === "prstClr" ? { white: "ffffff", red: "ff0000", green: "008000", blue: "0000ff", yellow: "ffff00", gray: "808080" }[val] || "000000" : "000000";
    let alpha = 1;
    for (const m of c.children) {
      const k = Number(m.getAttribute("val")) / 100000;
      if (m.localName === "lumMod") v = shade(v, l => l * k); else if (m.localName === "lumOff") v = shade(v, l => l + k);
      else if (m.localName === "tint") v = shade(v, l => l * k + 1 - k); else if (m.localName === "shade") v = shade(v, l => l * k); else if (m.localName === "alpha") alpha = k;
    }
    return "#" + v + (alpha < 1 ? hex2(alpha * 255) : "");
  };
  /** A CSS background from a fill; `undefined` means the element does not set one. */
  const fill = async (n, part, ph) => {
    for (const c of n?.children || []) {
      if (c.localName === "noFill") return "none";
      if (c.localName === "solidFill") return color(c, ph) || "none";
      if (c.localName === "gradFill") {
        const stops = kids(kid(c, "gsLst"), "gs").map(g => [Number(g.getAttribute("pos")) / 1000, color(g, ph)]).sort((a, b) => a[0] - b[0]).map(g => g[1] + " " + g[0] + "%").join(", ");
        return kid(c, "path") ? "radial-gradient(" + stops + ")" : "linear-gradient(" + (Number(kid(c, "lin")?.getAttribute("ang") || 0) / 60000 + 90) + "deg, " + stops + ")";
      }
      if (c.localName === "blipFill") { const u = await picture(c, part); return u ? "url(" + u + ") center / 100% 100% no-repeat" : "#8884"; }
      if (c.localName === "pattFill") return color(kid(c, "fgClr"), ph) || "none";
    }
  };
  const picture = async (blip, part) => { const id = attr(kid(blip, "blip"), "embed"), p = id && (await pack.rels(part)).get(id)?.path; return p ? pack.image(p) : null; };

  const phOf = sp => kid(sp, "nvSpPr", "nvPr", "ph") || kid(sp, "nvPicPr", "nvPr", "ph");
  const KIN = { ctrTitle: "title", subTitle: "body", obj: "body" };
  /** A placeholder with the same number or kind on the layout and the master. */
  const parentsOf = sp => {
    const ph = phOf(sp);
    if (!ph) return [];
    const type = ph.getAttribute("type") || "obj", idx = ph.getAttribute("idx");
    const pick = (x, loose) => {
      const all = kids(kid(x, "cSld", "spTree"), "sp").filter(phOf), at = (s, a) => phOf(s).getAttribute(a);
      return !loose && idx !== null && all.find(s => at(s, "idx") === idx) || all.find(s => (at(s, "type") || "obj") === type) || all.find(s => (KIN[at(s, "type") || "obj"] || at(s, "type")) === (KIN[type] || type));
    };
    return [pick(layout), pick(master, true)].filter(s => s && s !== sp);
  };

  const place = (n, x, t) => {
    const o = kid(x, "off"), e = kid(x, "ext"), num = (a, k) => Number(a?.getAttribute(k) || 0);
    const w = num(e, "cx") * t.sx, h = num(e, "cy") * t.sy;
    Object.assign(n.style, { left: (t.x + num(o, "x") * t.sx) / EMU + "px", top: (t.y + num(o, "y") * t.sy) / EMU + "px", width: w / EMU + "px", height: h / EMU + "px" });
    const turn2 = Number(x.getAttribute("rot") || 0) / 60000, fh = x.getAttribute("flipH") === "1", fv = x.getAttribute("flipV") === "1";
    n.style.transform = (turn2 ? "rotate(" + turn2 + "deg) " : "") + (fh || fv ? "scale(" + (fh ? -1 : 1) + "," + (fv ? -1 : 1) + ")" : "");
    return { w: w / EMU, h: h / EMU, fh, fv };
  };

  async function shapes(tree, part, t, skipFields) {
    const out = [];
    for (let s of tree?.children || []) {
      if (s.localName === "AlternateContent") s = kid(s, "Fallback")?.firstElementChild || kid(s, "Choice")?.firstElementChild || s;
      if (skipFields && phOf(s)) continue;
      if (kid(s, "nvSpPr", "cNvPr")?.getAttribute("hidden") === "1") continue;
      if (s.localName === "grpSp") {
        const x = kid(s, "grpSpPr", "xfrm"), g = (k, a, d) => Number(kid(x, k)?.getAttribute(a) ?? d);
        const sx = t.sx * (g("ext", "cx", 1) / (g("chExt", "cx", 1) || 1)), sy = t.sy * (g("ext", "cy", 1) / (g("chExt", "cy", 1) || 1));
        out.push(...await shapes(s, part, x ? { sx, sy, x: t.x + g("off", "x", 0) * t.sx - g("chOff", "x", 0) * sx, y: t.y + g("off", "y", 0) * t.sy - g("chOff", "y", 0) * sy } : t, skipFields));
      } else if (s.localName === "sp" || s.localName === "cxnSp") out.push(await shape(s, part, t));
      else if (s.localName === "pic") out.push(await photo(s, part, t));
      else if (s.localName === "graphicFrame") out.push(await frame(s, part, t));
    }
    return out.filter(Boolean);
  }

  async function photo(s, part, t) {
    const x = kid(s, "spPr", "xfrm") || parentsOf(s).map(p => kid(p, "spPr", "xfrm")).find(Boolean), n = el("div", { class: "at pic" });
    if (!x) return null;
    place(n, x, t);
    const u = await picture(kid(s, "blipFill"), part), alt = kid(s, "nvPicPr", "cNvPr")?.getAttribute("descr") || "";
    if (!u) { n.append(el("span", { class: "lost" }, T("image"))); return n; }
    const img = el("img", { src: u, alt }), r = kid(s, "blipFill", "srcRect"), c = k => Number(r?.getAttribute(k) || 0) / 100000, w = 1 - c("l") - c("r"), h = 1 - c("t") - c("b");
    if (w > 0 && h > 0) Object.assign(img.style, { width: 100 / w + "%", height: 100 / h + "%", left: -100 * c("l") / w + "%", top: -100 * c("t") / h + "%" });
    n.append(img);
    if (kid(s, "spPr", "prstGeom")?.getAttribute("prst") === "ellipse") n.style.borderRadius = "50%";
    return n;
  }

  async function shape(s, part, t) {
    const up = parentsOf(s), chain = [s, ...up], pr = kid(s, "spPr"), x = chain.map(c => kid(c, "spPr", "xfrm")).find(Boolean);
    if (!x) return null;
    const n = el("div", { class: "at" }), box = place(n, x, t), geom = chain.map(c => kid(c, "spPr", "prstGeom")).find(Boolean)?.getAttribute("prst"), custom = kid(pr, "custGeom");
    const refs = kid(s, "style"), fillRef = kid(refs, "fillRef"), lnRef = kid(refs, "lnRef");
    let back;
    for (const c of chain) { back = await fill(kid(c, "spPr"), part); if (back) break; }
    if (!back && Number(fillRef?.getAttribute("idx"))) back = color(fillRef);
    const ln = chain.map(c => kid(c, "spPr", "ln")).find(Boolean);
    let edge = await fill(ln, part);
    if (!edge && Number(lnRef?.getAttribute("idx"))) edge = color(lnRef);
    if (edge && !edge.startsWith("#")) edge = null;
    const thick = Math.max(1, Number(ln?.getAttribute("w") || 9525) / EMU), dash = kid(ln, "prstDash")?.getAttribute("val");
    const straight = /^(line|(straight|bent|curved)Connector\d?)$/.test(geom || "") || s.localName === "cxnSp";
    if (custom || straight || POLYGONS[geom]) {
      // The drawing below the text, in the coordinates of the shape.
      const art = svg("svg", { class: "art", viewBox: "0 0 " + Math.max(box.w, 1) + " " + Math.max(box.h, 1), preserveAspectRatio: "none" });
      const grad = back && !back.startsWith("#") && back !== "none", look = { fill: straight || !back || back === "none" ? "none" : grad ? back.match(/#[0-9a-f]{6,8}/i)?.[0] || "none" : back, stroke: edge || "none", "stroke-width": thick, "stroke-dasharray": dash && dash !== "solid" ? thick * 3 + " " + thick * 2 : "none" };
      const paths = custom ? kids(kid(custom, "pathLst"), "path").map(p => outline(p, box)) : straight ? ["M0 0L" + box.w + " " + box.h] : ["M" + POLYGONS[geom].split(",").map(p => p.split(" ").map((v, i) => parseFloat(v) / 100 * (i ? box.h : box.w)).join(" ")).join("L") + "Z"];
      art.append(...paths.map(d => svg("path", { d, ...look })));
      n.append(art);
    } else {
      if (back && back !== "none") n.style.background = back;
      if (edge) n.style.border = thick + "px " + (dash && dash !== "solid" ? "dashed " : "solid ") + edge;
      if (geom === "ellipse") n.style.borderRadius = "50%"; else if (/^(round|flowChartAlternate|wedgeRound)/.test(geom || "")) {
        const a = Number(/\d+/.exec(kid(pr, "prstGeom", "avLst", "gd")?.getAttribute("fmla") || "")?.[0] || 16667) / 100000;
        n.style.borderRadius = Math.min(box.w, box.h) * a + "px";
      }
    }
    const body = kid(s, "txBody");
    if (body && body.textContent.trim()) n.append(words(body, s, up, color(kid(refs, "fontRef")), box));
    return n;
  }

  /** A custom shape as an SVG path. */
  function outline(p, box) {
    const kx = box.w / (Number(p.getAttribute("w")) || box.w * EMU), ky = box.h / (Number(p.getAttribute("h")) || box.h * EMU);
    let last = [0, 0];
    return [...p.children].map(c => {
      const pts = kids(c, "pt").map(q => [Number(q.getAttribute("x")) * kx || 0, Number(q.getAttribute("y")) * ky || 0]);
      const cmd = { moveTo: "M", lnTo: "L", cubicBezTo: "C", quadBezTo: "Q" }[c.localName];
      if (c.localName === "close") return "Z";
      if (c.localName === "arcTo") {
        const g = k => Number(c.getAttribute(k)) || 0, rx = g("wR") * kx, ry = g("hR") * ky, a = g("stAng") / 60000 * Math.PI / 180, d = g("swAng") / 60000 * Math.PI / 180;
        const mid = [last[0] - rx * Math.cos(a), last[1] - ry * Math.sin(a)], end = [mid[0] + rx * Math.cos(a + d), mid[1] + ry * Math.sin(a + d)];
        last = end;
        return "A" + [rx, ry, 0, Math.abs(d) > Math.PI ? 1 : 0, d > 0 ? 1 : 0, ...end].join(" ");
      }
      if (!cmd || !pts.length) return "";
      last = pts.at(-1);
      return cmd + pts.map(q => q.join(" ")).join(" ");
    }).join("");
  }

  /** The text of a shape; missing properties are taken in turn from the layout, the master and the presentation's settings. */
  function words(body, s, up, own1, box) {
    const type = phOf(s)?.getAttribute("type") || (phOf(s) ? "obj" : ""), styles = kid(master, "txStyles"), base1 = kid(styles, type === "title" || type === "ctrTitle" ? "titleStyle" : ["obj", "body", "subTitle"].includes(type) ? "bodyStyle" : "otherStyle");
    const lists = [kid(body, "lstStyle"), ...up.map(u => kid(u, "txBody", "lstStyle")), base1, kid(pres, "defaultTextStyle")].filter(Boolean);
    const bodies = [body, ...up.map(u => kid(u, "txBody"))].map(b => kid(b, "bodyPr")).filter(Boolean), of = k => bodies.map(b => b.getAttribute(k)).find(v => v !== null);
    const inset = (k, d) => Number(of(k) ?? d) / EMU, out = el("div", { class: "words" }), scale = Number(kid(bodies[0], "normAutofit")?.getAttribute("fontScale") || 100000) / 100000;
    Object.assign(out.style, { padding: [inset("tIns", 45720), inset("rIns", 91440), inset("bIns", 45720), inset("lIns", 91440)].map(v => v + "px").join(" "), justifyContent: { ctr: "center", b: "flex-end" }[of("anchor")] || "flex-start", whiteSpace: of("wrap") === "none" ? "pre" : "pre-wrap" });
    if (/^vert/.test(of("vert") || "")) out.style.writingMode = "vertical-rl";
    if (of("vert") === "vert270") out.style.rotate = "180deg";
    if (box.fh !== box.fv && box.fh) out.style.transform = "scaleX(-1)";
    const counts = [];
    for (const p of kids(body, "p")) {
      const pPr = kid(p, "pPr"), lvl = Number(pPr?.getAttribute("lvl") || 0), levels = [pPr, ...lists.flatMap(l => [kid(l, "lvl" + (lvl + 1) + "pPr"), kid(l, "defPPr")])].filter(Boolean);
      const para = k => levels.map(l => l.getAttribute(k)).find(v => v !== null), runs = levels.map(l => kid(l, "defRPr")).filter(Boolean);
      const has = (...names) => { for (const l of levels) { const c = [...l.children].find(x => names.includes(x.localName)); if (c) return c; } return null; };
      const css = r => {
        const all = [r, ...runs].filter(Boolean), v = k => all.map(a => a.getAttribute(k)).find(x => x !== null), size2 = Number(v("sz") || 1800) / 100 * scale;
        const mine = color(kid(r, "solidFill")), c = mine || own1 || all.map(a => color(kid(a, "solidFill"))).find(Boolean) || "#" + (theme[map?.getAttribute("tx1") || "dk1"] || "000000"), on = k => /^(1|true)$/.test(v(k) || "");
        return { fontSize: size2 * 96 / 72 + "px", fontWeight: on("b") ? "700" : "400", fontStyle: on("i") ? "italic" : "normal", color: c, fontFamily: face1(all.map(a => kid(a, "latin")?.getAttribute("typeface")).find(Boolean)), textDecoration: [v("u") && v("u") !== "none" && "underline", v("strike") && v("strike") !== "noStrike" && "line-through"].filter(Boolean).join(" ") || "none", verticalAlign: Number(v("baseline")) > 0 ? "super" : Number(v("baseline")) < 0 ? "sub" : "baseline", textTransform: v("cap") === "all" ? "uppercase" : "none" };
      };
      const row = el("p"), space = n => { const k = has(n), pct = kid(k, "spcPct"), pts = kid(k, "spcPts"); return pts ? Number(pts.getAttribute("val")) / 100 * 96 / 72 + "px" : pct ? Number(pct.getAttribute("val")) / 100000 + "em" : "0"; };
      const spc = has("lnSpc"), pct = kid(spc, "spcPct"), firstRun = kids(p, "r")[0], look = css(kid(firstRun, "rPr") || kid(p, "endParaRPr"));
      Object.assign(row.style, { textAlign: { ctr: "center", r: "right", just: "justify", dist: "justify" }[para("algn")] || "left", marginTop: out.childElementCount ? space("spcBef") : "0", marginBottom: space("spcAft"), paddingLeft: Number(para("marL") || 0) / EMU + "px", textIndent: Number(para("indent") || 0) / EMU + "px", fontSize: look.fontSize, lineHeight: pct ? String(1.2 * Number(pct.getAttribute("val")) / 100000) : kid(spc, "spcPts") ? Number(kid(spc, "spcPts").getAttribute("val")) / 100 * 96 / 72 + "px" : "1.2" });
      const bullet = has("buNone", "buChar", "buAutoNum", "buBlip"), any = p.textContent.trim();
      counts.length = lvl + 1;
      if (bullet && bullet.localName !== "buNone" && any) {
        const n = counts[lvl] = (counts[lvl] ?? Number(bullet.getAttribute("startAt") || 1) - 1) + 1, kind = bullet.getAttribute("type") || "";
        // The Symbol and Wingdings fonts have signs of their own under ordinary numbers.
        const sign = bullet.localName === "buChar" ? (/^[\uf000-\uf0ff§ØüvqŸ]$/.test(bullet.getAttribute("char")) ? "•" : bullet.getAttribute("char")) : bullet.localName === "buBlip" ? "•" : (/^alpha/.test(kind) ? letters(n - 1)[/Uc/.test(kind) ? "toUpperCase" : "toLowerCase"]() : n) + (/ParenR/.test(kind) ? ")" : ".");
        const mark1 = el("span", { class: "bullet" }, sign);
        Object.assign(mark1.style, { fontSize: look.fontSize, color: color(has("buClr")) || look.color, minWidth: Math.max(0, -Number(para("indent") || 0)) / EMU + "px" });
        row.append(mark1);
      } else if (any) counts[lvl] = undefined;
      for (const r of p.children) {
        if (r.localName === "br") { row.append(el("br")); continue; }
        if (r.localName !== "r" && r.localName !== "fld") continue;
        const span = el("span", {}, (kid(r, "t")?.textContent || "").replaceAll("\t", "    "));
        Object.assign(span.style, css(kid(r, "rPr")));
        row.append(span);
      }
      if (!any) row.append(el("br"));
      out.append(row);
    }
    return out;
  }

  async function frame(s, part, t) {
    const n = el("div", { class: "at" }), x = kid(s, "xfrm"), tbl = kid(s, "graphic", "graphicData", "tbl");
    if (!x) return null;
    place(n, x, t);
    if (!tbl) { n.classList.add("missing"); n.append(el("span", { class: "lost" }, kid(s, "graphic", "graphicData", "chart") ? T("chart") : T("object"))); return n; }
    const cols = kids(kid(tbl, "tblGrid"), "gridCol").map(c => Number(c.getAttribute("w")) / EMU), accent = "#" + (theme.accent1 || "4472c4"), banded = kid(tbl, "tblPr")?.getAttribute("bandRow") === "1", header = kid(tbl, "tblPr")?.getAttribute("firstRow") === "1";
    const table = el("table"), group = el("colgroup", {}, cols.map(w => { const c = el("col"); c.style.width = w + "px"; return c; }));
    table.append(group);
    for (const [i, r] of kids(tbl, "tr").entries()) {
      const tr = el("tr");
      tr.style.height = Number(r.getAttribute("h")) / EMU + "px";
      for (const c of kids(r, "tc")) {
        if (c.getAttribute("hMerge") === "1" || c.getAttribute("vMerge") === "1") continue;
        const td = el("td", { colspan: c.getAttribute("gridSpan"), rowspan: c.getAttribute("rowSpan") }), pr = kid(c, "tcPr"), head = header && i === 0;
        td.style.background = await fill(pr, part) || (head ? accent : banded && i % 2 ? "#" + shade(theme.accent1 || "4472c4", l => l * 0.2 + 0.8) : "none");
        td.style.verticalAlign = { ctr: "middle", b: "bottom" }[pr?.getAttribute("anchor")] || "top";
        if (kid(c, "txBody")) td.append(words(kid(c, "txBody"), c, [], head ? "#ffffff" : null, {}));
        tr.append(td);
      }
      table.append(tr);
    }
    n.style.height = "auto";
    n.append(table);
    return n;
  }

  const out = [], whole = { sx: 1, sy: 1, x: 0, y: 0 };
  for (const [x, p] of [[own, path], [layout, layoutPath], [master, masterPath]]) {
    const bg = kid(x, "cSld", "bg"), back = await fill(kid(bg, "bgPr"), p) || color(kid(bg, "bgRef"));
    if (back) { const b = el("div", { class: "back-drop" }); b.style.background = back; out.push(b); break; }
  }
  if (own.getAttribute("showMasterSp") !== "0") {
    if (layout?.getAttribute("showMasterSp") !== "0") out.push(...await shapes(kid(master, "cSld", "spTree"), masterPath, whole, true));
    out.push(...await shapes(kid(layout, "cSld", "spTree"), layoutPath, whole, true));
  }
  out.push(...await shapes(kid(own, "cSld", "spTree"), path, whole, false));
  return out;
}
