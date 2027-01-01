"use strict";
// Selecting, viewing images, the text editor, new files and uploading.

// ---- selecting ----

/** Selected items by path, and the row from which selecting with Shift is counted. */
var picked = new Map();
let anchor = null;
const bar = $("picked");
const shownRows = () => [...main.querySelectorAll(".tree .row")].filter(r => rows.has(r));

function countPicked() {
  const shown = new Set();
  for (const r of shownRows()) {
    const f = rows.get(r), on = picked.has(f.path);
    shown.add(f.path);
    r.classList.toggle("on", on);
    r.classList.toggle("cut", isCut(f.path));
    r.querySelector(".name").setAttribute("aria-current", on);
  }
  // What is hidden in a collapsed folder must not stay selected: nobody would see it.
  for (const p of picked.keys()) if (!shown.has(p)) picked.delete(p);
  const items = [...picked.values()], can = items.reduce((a, f) => a & allowed(f.path), ALL);
  bar.hidden = !items.length;
  document.body.classList.toggle("picking", items.length > 0);
  if (!items.length) return;
  const roots = scope.link && !scope.link.folder && items.some(f => !f.path.includes("/"));
  bar.replaceChildren(
    el("button", { class: "dots", type: "button", title: T("Clear selection"), "aria-label": T("Clear the whole selection"), onclick: clearPicked }, icon("close")),
    el("span", { class: "count", role: "status" }, Tn("{} item|{} items", items.length), el("span", { class: "soft small" }, " · " + size(topOnly(items).reduce((a, f) => a + f.size, 0)))),
    ...[
      can & SHARE && action(T("Share"), "quiet", () => shareDialog(topOnly(items))),
      can & DOWNLOAD && action(T("Download"), "quiet", () => downloadAll(topOnly(items))),
      items.every(canMove) && action(T("Cut"), "quiet", () => keepClip(topOnly(items), true)),
      items.every(canCopy) && action(T("Copy"), "quiet", () => keepClip(topOnly(items), false)),
      items.length === 1 && canMove(items[0]) && action(T("Rename"), "quiet", () => renameDialog(items[0])),
      can & EDIT && !roots && action(T("Move to trash"), "quiet red", () => removeDialog(topOnly(items))),
    ].filter(Boolean));
}
/** A selected folder also covers what was selected inside it. */
const topOnly = items => items.filter(f => !items.some(g => g !== f && g.dir && f.path.startsWith(g.path + "/")));

function clearPicked() {
  picked.clear();
  anchor = null;
  countPicked();
}
const setPicked = (f, on) => on ? picked.set(f.path, f) : picked.delete(f.path);

/** Everything between two rows visible on the screen. */
function range(a, b) {
  const all = shownRows().map(r => rows.get(r)), i = all.findIndex(f => f.path === a), j = all.findIndex(f => f.path === b);
  return i < 0 || j < 0 ? all.filter(f => f.path === b) : all.slice(Math.min(i, j), Math.max(i, j) + 1);
}

/** Selecting like in Windows Explorer. */
function pickLikeWindows(f, e) {
  const ctrl = e.ctrlKey || e.metaKey;
  if (e.shiftKey && anchor) {
    if (!ctrl) picked.clear();
    range(anchor, f.path).forEach(x => setPicked(x, true));
  } else {
    if (ctrl) setPicked(f, !picked.has(f.path)); else { picked.clear(); setPicked(f, true); }
    anchor = f.path;
  }
  countPicked();
}
const openItem = f => go(at(f.dir ? "files" : "file", f.path));
const rowAt = target => { const r = target.closest?.(".row"); return r && rows.has(r) ? r : null; };

let pointer = "mouse";
addEventListener("pointerdown", e => { pointer = e.pointerType; }, true);

main.addEventListener("click", e => {
  const r = rowAt(e.target);
  if (e.target.closest("button")) return;
  if (!r) { if (picked.size && !e.target.closest("a, input, dialog")) clearPicked(); return; }
  const f = rows.get(r);
  if (e.detail === 0) return; // Enter on a selected row opens it like an ordinary link
  e.preventDefault();
  if (pointer === "mouse") return pickLikeWindows(f, e);
  // Touch: a tap opens, and while selecting it adds or removes.
  if (!picked.size) return void openItem(f);
  setPicked(f, !picked.has(f.path));
  anchor = f.path;
  countPicked();
});
main.addEventListener("dblclick", e => {
  const r = rowAt(e.target);
  if (r && pointer === "mouse" && !e.target.closest("button") && !e.ctrlKey && !e.shiftKey) openItem(rows.get(r));
});
// Shift and a double click would also select text on the page.
main.addEventListener("mousedown", e => { if (rowAt(e.target) && (e.shiftKey || e.detail > 1)) e.preventDefault(); });
main.addEventListener("contextmenu", e => {
  const r = rowAt(e.target);
  if (!r) return;
  e.preventDefault();
  if (pointer !== "mouse") return;
  const f = rows.get(r);
  if (!picked.has(f.path)) pickLikeWindows(f, {});
  const items = topOnly([...picked.values()]), can = items.reduce((a, f) => a & allowed(f.path), ALL);
  openMenu(r.querySelector(".dots"), items.length === 1 ? menuOf(items[0]) : [
    menuNote(Tn("{} item|{} items", items.length)),
    !!(can & SHARE) && item(T("Share…"), () => shareDialog(items)),
    !!(can & DOWNLOAD) && item(T("Download"), () => downloadAll(items)),
    ...moveItems(items),
    !!(can & EDIT) && item(T("Move to trash…"), () => removeDialog(items), "red"),
  ], { x: e.clientX, y: e.clientY });
});

document.addEventListener("keydown", e => {
  if (dialog.open || popup.matches(":popover-open") || e.target.closest?.("input, textarea, select") || e.target.shadowRoot) return;
  const list = shownRows();
  if (!list.length) return;
  const now = rowAt(document.activeElement || main), i = list.indexOf(now), f = now && rows.get(now);
  if (e.key === "Escape" && picked.size) return clearPicked();
  if (e.key.toLowerCase() === "a" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); list.forEach(r => setPicked(rows.get(r), true)); return countPicked(); }
  if (e.key === "Delete" && picked.size) return void bar.querySelector(".red")?.click();
  if (e.key === " " && f) { e.preventDefault(); return pickLikeWindows(f, { ctrlKey: true }); }
  if ((e.key === "ArrowDown" || e.key === "ArrowUp") && !e.altKey) {
    const next = list[i < 0 ? 0 : i + (e.key === "ArrowDown" ? 1 : -1)];
    if (!next) return;
    e.preventDefault();
    next.querySelector(".name").focus();
    if (!e.ctrlKey) pickLikeWindows(rows.get(next), { shiftKey: e.shiftKey });
  }
  if ((e.key === "ArrowRight" || e.key === "ArrowLeft") && f?.dir && opened.has(f.path) !== (e.key === "ArrowRight")) now.querySelector("button.arrow").click();
});

/** Touch: holding selects, and dragging without lifting the finger selects further rows. */
let hold = null;
const endHold = () => { clearTimeout(hold?.timer); clearInterval(hold?.scroll); hold = null; };
main.addEventListener("touchstart", e => {
  endHold();
  const r = rowAt(e.target);
  if (!r || e.touches.length > 1 || e.target.closest("button")) return;
  const { clientX: x, clientY: y } = e.touches[0], f = rows.get(r);
  hold = { x, y, on: false };
  hold.timer = setTimeout(() => {
    hold.on = true;
    hold.before = new Map(picked);
    hold.from = anchor = f.path;
    setPicked(f, true);
    countPicked();
    navigator.vibrate?.(12);
  }, 420);
}, { passive: true });
main.addEventListener("touchmove", e => {
  if (!hold) return;
  const { clientX: x, clientY: y } = e.touches[0];
  if (!hold.on) { if (Math.hypot(x - hold.x, y - hold.y) > 10) endHold(); return; }
  e.preventDefault();
  hold.x = x; hold.y = y;
  const spread = () => {
    const r = rowAt(document.elementFromPoint(innerWidth / 2, hold.y) || main);
    if (!r) return;
    picked = new Map(hold.before);
    range(hold.from, rows.get(r).path).forEach(f => setPicked(f, true));
    countPicked();
  };
  spread();
  // At the edge of the screen the list scrolls by itself.
  clearInterval(hold.scroll);
  const step = y < 90 ? -12 : y > innerHeight - 130 ? 12 : 0;
  if (step) hold.scroll = setInterval(() => { scrollBy(0, step); spread(); }, 16);
}, { passive: false });
main.addEventListener("touchend", e => { if (hold?.on) e.preventDefault(); endHold(); });
main.addEventListener("touchcancel", endHold);

async function downloadAll(items) {
  let url;
  if (items.length === 1) url = download(items[0].path);
  else url = "/api/download?" + query({ pick: (await api("pick", null, { paths: items.map(f => f.path), link: scope.token })).pick, link: scope.token });
  const a = el("a", { href: url, download: true });
  document.body.append(a);
  a.click();
  a.remove();
}

// ---- opening files ----

/** Where the open file was chosen; closing it goes back there, to the same place of the list. */
let cameFrom = null;
const closeFile = () => go(cameFrom?.hash ?? at("files", parent(route().path)));
document.addEventListener("keydown", e => {
  if (e.key === "Escape" && !e.defaultPrevented && document.body.classList.contains("viewing") && route().tab === "file" && !dialog.open && !popup.matches(":popover-open")) closeFile();
});

const viewUrl = path => "/api/view?" + query({ path, link: scope.token });
const isMd = n => /\.(md|markdown|mdown|mkd)$/i.test(n);
/** These are not opened as text, though something could be read out of the bytes. */
const media = n => /\.(mp[34]|m4[av]|mkv|avi|mov|webm|ogg|flac|wav|heic|tiff?|psd)$/i.test(n);
/** The largest file opened whole; longer text is shown in fragments, read only. */
const WHOLE = 16 << 20;

async function fileView(path) {
  const name = base(path), can = allowed(path), alone = scope.link && !scope.link.folder && scope.link.count === 1;
  document.title = name + " – " + APP;
  const f = { path, name };
  const line = (...tools) => pathLine(alone ? "" : path, null, ...tools, can & DOWNLOAD && alone && el("a", { class: "button", href: download(path), download: true }, T("Download")), !alone && dots(name, () => fileMenu(f).filter(x => x?.textContent !== T("Open"))),
    !alone && el("button", { class: "dots", type: "button", title: T("Close (Esc)"), "aria-label": T("Close"), onclick: closeFile }, icon("close")));
  if (imageName(name)) return imageView(path, line);
  const file = new Remote(path), head = await file.read(0, 65536);
  const swap = view => { dropEditor(); main.replaceChildren(...view.filter(Boolean)); view.ready?.(); };
  const bytes = () => action(T("Show bytes"), "quiet", () => swap(hexView(file, line)));
  const cannot = text => [line(), empty(el("p", {}, text), el("p", { class: "steps" }, can & DOWNLOAD ? el("a", { class: "button", href: download(path), download: true }, T("Download file")) : null, bytes()))];
  /** Text taken out of something else, so without saving. */
  const extracted = async (b, title, why, back) => {
    const cs = guessCharset(b);
    if (!cs) throw new Error(T("This file cannot be shown as text."));
    await loadEditor();
    return editorView({ path, name: title, bytes: b, charset: cs, readOnly: true, why, line: (...x) => line(back, ...x) });
  };
  try {
    if (new TextDecoder("latin1").decode(head.subarray(0, 1024)).includes("%PDF-")) return await pdfView(file, head, line);
    if (starts(head, 0xd0, 0xcf, 0x11, 0xe0)) return cannot(officeName(name) ? T("This document is protected with a password, so it cannot be shown here.") : T("This document is in a format from before 2007. Saved in the new format (.docx, .xlsx, .pptx) it will open here."));
    if (starts(head, 0x50, 0x4b) && officeName(name)) return await officeView(file, name, line, () => zipView(file, name, line, swap, extracted, bytes).then(swap).catch(failed));
    if (starts(head, 0x50, 0x4b, 3, 4) || starts(head, 0x50, 0x4b, 5, 6)) return await zipView(file, name, line, swap, extracted, bytes);
    if (starts(head, 0x1f, 0x8b) && file.size <= WHOLE) return await extracted(await inflate(await file.all(0, file.size), "gzip", WHOLE), name.replace(/\.t?gz$/i, ""), T("Unpacked for viewing."));
  } catch (e) { return cannot(e.message); }
  if (media(name)) return cannot(T("Files of this kind cannot be shown here."));
  const part = file.size > WHOLE;
  let charset = guessCharset(head, head.length < file.size);
  if (!charset) return hexView(file, line);
  const all = part ? null : head.length === file.size ? head : await file.all(0, file.size);
  if (all) charset = guessCharset(all) || charset;
  await loadEditor();
  if (part) return partsView(file, name, charset, line);
  return editorView({ path, name, bytes: all, charset, rev: file.rev, readOnly: !(can & EDIT), why: !(can & EDIT) && T("Read only."), line });
}

/** Enormous text, e.g. a log: fragment by fragment, from the end or from the start. */
async function partsView(file, name, charset, line) {
  const LEN = 2 << 20, pages = Math.ceil(file.size / LEN);
  let n = /\.(log|out|trace)$/i.test(name) ? pages - 1 : 0;
  const make = async () => {
    const step = (label, title, to) => el("button", { type: "button", class: "quiet", title, "aria-label": title, disabled: to < 0 || to >= pages, onclick: () => { n = to; make().then(v => { dropEditor(); main.replaceChildren(...v); v.ready(); }).catch(failed); } }, label);
    const v = editorView({ path: file.path, name, bytes: await file.all(n * LEN, Math.min(LEN, file.size - n * LEN)), charset, readOnly: true, why: T("Large file: view only."), line });
    v.push(el("div", { class: "steps" }, step("«", T("Start of the file"), 0), step("‹", T("Earlier fragment"), n - 1), el("span", { class: "soft small" }, T("fragment {} of {}", (n + 1), pages)), step("›", T("Next fragment"), n + 1), step("»", T("End of the file"), pages - 1)));
    return v;
  };
  return make();
}

/** The contents of an archive, or the text of a document that is an archive inside too. */
async function zipView(file, name, line, swap, extracted, bytes) {
  const items = await zipList(file), inner = /\.docx$/i.test(name) ? "word/document.xml" : /\.od[tsp]$/i.test(name) ? "content.xml" : null;
  const list = () => [line(bytes()), el("div", { class: "inside" }, el("p", { class: "soft small" }, T("Inside: {}.", files(items.filter(x => !x.name.endsWith("/")).length))), long(items.filter(x => !x.name.endsWith("/")), x => el("li", {},
    el("span", { class: "name" }, el("button", { type: "button", class: "plain", onclick: async e => {
      e.target.disabled = true;
      try {
        swap(await extracted(await zipRead(file, x), base(x.name), T("A file from an archive: view only."), el("button", { type: "button", class: "quiet", onclick: () => swap(list()) }, T("‹ contents"))));
      } catch (err) { failed(err); }
      e.target.disabled = false;
    } }, x.name)), el("span", { class: "soft small num" }, size(x.size)))))];
  const doc = inner && items.find(x => x.name === inner);
  if (!doc) return list();
  const text = documentText(new TextDecoder().decode(await zipRead(file, doc)));
  return extracted(new TextEncoder().encode(text), name + ".txt", T("Just the text of the document, without its look."), el("button", { type: "button", class: "quiet", onclick: () => swap(list()) }, T("Contents")));
}

async function imageView(path, line) {
  const dir = parent(path);
  const all = (await api("list", { path: dir || undefined, link: scope.token }).catch(() => [])).filter(f => !f.dir && imageName(f.name)).sort(order).map(f => inside(dir, f.name));
  const i = all.indexOf(path), show = n => { if (all[n]) location.replace(at("file", all[n])); return !!all[n]; };
  const img = el("img", { src: viewUrl(path), alt: base(path), draggable: "false", onerror: () => img.replaceWith(el("p", { class: "soft" }, T("This image could not be shown."))) });
  const frame = el("div", { class: "photo", tabindex: "-1" }, img);
  zoomable(frame, img, (by, ask) => ask ? !!all[i + by] : show(i + by));
  const step = (label, n) => el("button", { class: "quiet", type: "button", disabled: !all[n], onclick: () => show(n) }, label);
  const out = [line(), frame, all.length > 1 && el("div", { class: "steps" }, step(T("‹ previous image"), i - 1), el("span", { class: "soft small" }, T("{} of {}", (i + 1), all.length)), step(T("next image ›"), i + 1))];
  out.ready = () => frame.focus({ preventScroll: true });
  return out;
}

// ---- the editor ----

let editorFile = null;
/** The editor is large, so it is downloaded only when a file is opened for the first time. */
const loadEditor = () => editorFile ??= new Promise((ok, no) => {
  document.head.append(el("script", { src: "/editor.js?v=3", onload: ok, onerror: () => { editorFile = null; no(new Error(T("The editor could not be loaded."))); } }));
});

/** The open editor; `dirty` tells that it has unsaved changes. */
let editing = null;
function dropEditor() {
  leaveDoc();
  editing?.close();
  editing = null;
}
addEventListener("beforeunload", e => { if (editing?.dirty) e.preventDefault(); });

/** An attempt to leave with unsaved changes goes back to the editor and asks. */
function keepEditing() {
  if (!editing?.dirty || location.hash === editing.hash) return false;
  const target = location.hash, e = editing;
  history.pushState(null, "", e.hash);
  popup.hidePopover();
  const leave = () => { e.dirty = false; dialog.close(); location.hash = target || "#/"; };
  openDialog(T("Save the changes?"), el("p", {}, T("The file “{}” has changes that are not saved yet.", e.name)),
    el("div", { class: "foot" }, closeButton(T("Back to the file")), action(T("Discard changes"), "quiet", leave), action(T("Save"), "", async () => { if (await e.save()) leave(); })));
  return true;
}

function editorView({ path, name, bytes, charset, rev, readOnly, why, line }) {
  let text = decodeAs(bytes, charset), crlf = /\r\n/.test(text), recoded = false;
  const kind = "lang:" + (name.includes(".") ? name.split(".").at(-1).toLowerCase() : name), md = isMd(name), host = el("div", { class: "code" }), page = el("article", { class: "page", tabindex: "0" });
  const state = el("span", { class: "soft small", role: "status" }, why || "");
  const saveButton = action(T("Save"), "", () => self.save());
  const image = src => /^[a-z][a-z0-9+.-]*:|^\/\//i.test(src) ? null : viewUrl(resolve(parent(path), src));
  let editor, timer;
  const draw = () => page.replaceChildren(...Editor.preview(editor.text(), image));
  const self = {
    name, hash: location.hash, dirty: false,
    close: () => editor?.close(),
    async save(over) {
      if (readOnly) return false;
      const sent = editor.doc();
      let data;
      try { data = encodeAs(editor.text(crlf), charset); } catch (e) { wrongCharset(e.message); return false; }
      state.textContent = T("Saving…");
      try {
        const r = await putFile({ path, base: over ?? rev, link: scope.token }, new Blob([data]));
        rev = r.rev;
        recoded = false;
        self.dirty = editor.doc() !== sent; // somebody may have kept typing while it was being saved
        saveButton.disabled = !self.dirty;
        state.textContent = T("Saved at {}", new Date().toLocaleTimeString(LOCALE, { timeStyle: "short" }));
        return true;
      } catch (e) {
        state.textContent = T("Not saved.");
        if (e.code !== 409) { toast(e.message); return false; }
        conflict(e.message);
        return false;
      }
    },
  };
  function wrongCharset(text) {
    state.textContent = T("Not saved.");
    openDialog(T("It cannot be saved in this encoding"), el("p", {}, text),
      el("div", { class: "foot" }, closeButton(T("Back to the editor")), action(T("Save as UTF-8"), "", async () => { charset = "utf-8"; listCharsets(); dialog.close(); await self.save(); })));
  }
  function conflict(text) {
    openDialog(T("The file has changed in the meantime"), el("p", {}, T("{} Nothing was overwritten, and your changes are still in the editor.", sentence(text))),
      el("div", { class: "foot" }, closeButton(T("Back to the editor")),
        action(T("Save as a copy"), "quiet", async () => {
          const r = await putFile({ path, link: scope.token }, new Blob([encodeAs(editor.text(crlf), charset)]));
          self.dirty = false;
          dialog.close();
          toast(T("Saved as {}.", base(r.path)));
          await go(at("file", r.path));
        }),
        action(T("Replace the other version"), "danger", async () => {
          const r = await fetch(viewUrl(path));
          dialog.close();
          if (r.ok) await self.save(Number(r.headers.get("X-Rev"))); else toast(T("This file no longer exists. Save it as a copy."));
        })));
  }
  const tool = (label, title, cmd, cls = "") => el("button", { class: "tool " + cls, type: "button", title, "aria-label": title, onmousedown: e => e.preventDefault(), onclick: () => editor.run(cmd) }, label);
  const tools = el("div", { class: "tools", role: "toolbar", "aria-label": T("Editor tools") },
    !readOnly && [tool("↶", T("Undo"), "undo"), tool("↷", T("Redo"), "redo")], tool(T("search"), T("Find and replace (Ctrl+F)"), "find"),
    md && !readOnly && [tool("B", T("Bold (Ctrl+B)"), "bold", "b"), tool("I", T("Italic (Ctrl+I)"), "italic", "i"), tool("S", T("Strikethrough"), "strike", "s"), tool("H", T("Heading"), "heading", "b"),
      tool("•", T("List"), "list"), tool("1.", T("Numbered list"), "numbers"), tool("☑", T("Task list"), "task"), tool("❝", T("Quote"), "quote"), tool("</>", T("Code"), "code"), tool("link", T("Link (Ctrl+K)"), "link"), tool(T("table"), T("Table"), "table")]);
  const work = el("div", { class: "work" }, host, md && page);
  const modes = [["edit", readOnly ? T("Source") : T("Edit")], ["both", T("Side by side")], ["read", T("Preview")]];
  const tabs = md && el("div", { class: "tabs", role: "group", "aria-label": T("View") }, modes.map(([m, label]) => el("button", { type: "button", class: "tool " + m, onclick: () => mode(m) }, label)));
  function mode(m) {
    work.dataset.mode = m;
    tools.hidden = m === "read";
    if (tabs) for (const b of tabs.children) b.setAttribute("aria-pressed", b.classList.contains(m));
    if (m !== "edit") draw();
    if (m !== "read" && matchMedia("(hover: hover)").matches) editor.focus();
  }
  // The strip below the editor: the cursor position, the file type, the encoding and the line endings.
  const touch = () => { if (!self.dirty) { self.dirty = true; saveButton.disabled = false; state.textContent = T("Unsaved changes"); } };
  const place = el("span", { class: "place" }), known = localStorage.getItem(kind);
  const guessed = Editor.guess(name, text), language = known !== null && (known === "" || Editor.languages.includes(known)) ? known : guessed;
  const option = (value, label, on) => el("option", { value, selected: on }, label);
  const kinds = el("select", { "aria-label": T("File type"), title: T("File type"), onchange: () => { editor.setLanguage(kinds.value); if (kinds.value === guessed) localStorage.removeItem(kind); else localStorage.setItem(kind, kinds.value); } },
    option("", T("Plain text"), !language), Editor.languages.map(l => option(l, l, l === language)));
  const charsets = el("select", { "aria-label": T("Encoding"), title: T("Encoding"), onchange: () => {
    const [how, cs] = charsets.value.split(":");
    if (how === "read") {
      if (self.dirty && !recoded) toast(T("Save or discard the changes first."));
      else { charset = cs; text = decodeAs(bytes, cs); start(); }
    } else if (cs !== charset) { charset = cs; recoded = true; touch(); }
    listCharsets();
  } });
  const listCharsets = () => charsets.replaceChildren(
    option("now:", charsetName(charset), true),
    el("optgroup", { label: T("Read as") }, CHARSETS.map(([c, l]) => option("read:" + c, l))),
    readOnly ? "" : el("optgroup", { label: T("Save as") }, CHARSETS.filter(c => !READ_ONLY.includes(c[0])).map(([c, l]) => option("save:" + c, l))));
  listCharsets();
  const ends = el("select", { "aria-label": T("Line endings"), title: T("Line endings"), disabled: readOnly, onchange: () => { crlf = ends.value === "crlf"; touch(); } }, option("lf", "LF", !crlf), option("crlf", "CRLF", crlf));
  let wrap = localStorage.getItem("wrap") !== "0";
  const wraps = el("button", { type: "button", class: "tool", title: T("Wrap long lines"), "aria-pressed": String(wrap), onclick: () => { wrap = !wrap; localStorage.setItem("wrap", wrap ? "1" : "0"); wraps.setAttribute("aria-pressed", wrap); editor.wrap(wrap); } }, T("wrap"));
  const foot = el("div", { class: "strip foot-strip" }, place, kinds, charsets, ends, wraps);
  const out = [line(state, !readOnly && saveButton), el("div", { class: "editor card" }, el("div", { class: "strip" }, tools, tabs), work, foot)];
  function start() {
    editor?.close();
    const box = el("div", { class: "root" });
    host.replaceChildren(box);
    editor = Editor.open(box, {
      text: text.replace(/^\ufeff/, ""), name, language: kinds.value, wrap, readOnly, phrases: EDITOR, label: T("Contents of the file {}", name), save: () => self.save(),
      moved: (l, c, n) => { place.textContent = T("line {}, column {}{}", l, c, (n ? T(" · {} selected", n) : "")); },
      changed: () => {
        touch();
        clearTimeout(timer);
        if (work.dataset.mode === "both") timer = setTimeout(draw, 150);
      },
    });
  }
  out.ready = () => {
    editing = self;
    start();
    saveButton.disabled = true;
    mode(md && (text.trim() || readOnly) ? "read" : "edit");
  };
  return out;
}

/** An image given in a Markdown file relative to the folder the file is in. */
function resolve(dir, src) {
  const out = src.startsWith("/") ? [] : dir.split("/").filter(Boolean);
  let clean = src.split(/[?#]/)[0];
  try { clean = decodeURIComponent(clean); } catch { /* a % sign in the name */ }
  for (const p of clean.split("/")) if (p === "..") out.pop(); else if (p && p !== ".") out.push(p);
  return out.join("/");
}

// ---- new files ----

function chooseFiles(dir) {
  const i = el("input", { type: "file", multiple: true, onchange: () => send(dir, i.files) });
  i.click();
}

function nameDialog(title, value, label, run, whole) {
  const [row, name] = input(T("New name"), { required: true, value, maxlength: 200, autocomplete: "off", spellcheck: "false" });
  openDialog(title, form(label, async () => { await run(name.value.trim()); }, row), el("div", { class: "foot" }, closeButton(T("Cancel"))));
  const dot = whole ? 0 : value.lastIndexOf(".");
  name.focus();
  name.setSelectionRange(0, dot > 0 ? dot : value.length);
}

const newFile = (dir, value) => nameDialog(T("New file"), value, T("Create"), async name => {
  const r = await putFile({ path: inside(dir, /\./.test(name) ? name : name + value.slice(value.lastIndexOf("."))), link: scope.token }, new Blob([]));
  dialog.close();
  await go(at("file", r.path));
});

const newMenu = dir => [
  pasteItem(dir),
  el("hr"),
  item(T("New Markdown file"), () => newFile(dir, T("note.md"))),
  item(T("New text file"), () => newFile(dir, T("note.txt"))),
  item(T("New folder"), () => nameDialog(T("New folder"), T("New folder"), T("Create"), async name => {
    await api("mkdir", null, { path: inside(dir, name), link: scope.token });
    dialog.close();
    await render();
  })),
  el("hr"),
  item(T("Upload files…"), () => chooseFiles(dir)),
];

/** A link that only allows adding files. */
const dropBox = () => [empty(el("p", {}, T("{} asks for files. You can upload them here, but you will not see what is already in the folder.", scope.link.from)), el("button", { type: "button", onclick: () => chooseFiles("") }, T("Choose files")))];

function lockedGate(token) {
  const [row, pass] = input(T("Password"), { type: "password", autocomplete: "off", required: true });
  feel("ok");
  main.replaceChildren(el("div", { class: "card login" }, el("h1", {}, T("This link requires a password")),
    form(T("Open"), async () => { await api("unlock", null, { link: token, password: pass.value }); await render(); }, row)));
  pass.focus();
}

start();
