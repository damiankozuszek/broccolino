"use strict";
// Zaznaczanie, podgląd obrazów, edytor tekstu, nowe pliki i wysyłanie.

// ---- zaznaczanie ----

/** Zaznaczone pozycje według ścieżki i wiersz, od którego liczy się zaznaczenie z Shiftem. */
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
  // To, co schowało się w zwiniętym folderze, nie może zostać zaznaczone: nikt by tego nie widział.
  for (const p of picked.keys()) if (!shown.has(p)) picked.delete(p);
  const items = [...picked.values()], can = items.reduce((a, f) => a & allowed(f.path), ALL);
  bar.hidden = !items.length;
  document.body.classList.toggle("picking", items.length > 0);
  if (!items.length) return;
  const roots = scope.link && !scope.link.folder && items.some(f => !f.path.includes("/"));
  bar.replaceChildren(
    el("button", { class: "dots", type: "button", title: "Odznacz", "aria-label": "Odznacz wszystko", onclick: clearPicked }, icon("close")),
    el("span", { class: "count", role: "status" }, plural(items.length, "pozycja", "pozycje", "pozycji"), el("span", { class: "soft small" }, " · " + size(topOnly(items).reduce((a, f) => a + f.size, 0)))),
    ...[
      can & SHARE && action("Udostępnij", "quiet", () => shareDialog(topOnly(items))),
      can & DOWNLOAD && action("Pobierz", "quiet", () => downloadAll(topOnly(items))),
      items.every(canMove) && action("Wytnij", "quiet", () => keepClip(topOnly(items), true)),
      items.every(canCopy) && action("Kopiuj", "quiet", () => keepClip(topOnly(items), false)),
      items.length === 1 && canMove(items[0]) && action("Zmień nazwę", "quiet", () => renameDialog(items[0])),
      can & EDIT && !roots && action("Przenieś do kosza", "quiet red", () => removeDialog(topOnly(items))),
    ].filter(Boolean));
}
/** Zaznaczony folder obejmuje też to, co zaznaczono w jego środku. */
const topOnly = items => items.filter(f => !items.some(g => g !== f && g.dir && f.path.startsWith(g.path + "/")));

function clearPicked() {
  picked.clear();
  anchor = null;
  countPicked();
}
const setPicked = (f, on) => on ? picked.set(f.path, f) : picked.delete(f.path);

/** Wszystko między dwoma wierszami widocznymi na ekranie. */
function range(a, b) {
  const all = shownRows().map(r => rows.get(r)), i = all.findIndex(f => f.path === a), j = all.findIndex(f => f.path === b);
  return i < 0 || j < 0 ? all.filter(f => f.path === b) : all.slice(Math.min(i, j), Math.max(i, j) + 1);
}

/** Zaznaczanie jak w Eksploratorze Windows. */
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
const openItem = f => go(at(f.dir ? "pliki" : "plik", f.path));
const rowAt = target => { const r = target.closest?.(".row"); return r && rows.has(r) ? r : null; };

let pointer = "mouse";
addEventListener("pointerdown", e => { pointer = e.pointerType; }, true);

main.addEventListener("click", e => {
  const r = rowAt(e.target);
  if (e.target.closest("button")) return;
  if (!r) { if (picked.size && !e.target.closest("a, input, dialog")) clearPicked(); return; }
  const f = rows.get(r);
  if (e.detail === 0) return; // Enter na zaznaczonym wierszu otwiera go jak zwykły link
  e.preventDefault();
  if (pointer === "mouse") return pickLikeWindows(f, e);
  // Dotyk: stuknięcie otwiera, a gdy trwa zaznaczanie, dodaje albo odejmuje.
  if (!picked.size) return void openItem(f);
  setPicked(f, !picked.has(f.path));
  anchor = f.path;
  countPicked();
});
main.addEventListener("dblclick", e => {
  const r = rowAt(e.target);
  if (r && pointer === "mouse" && !e.target.closest("button") && !e.ctrlKey && !e.shiftKey) openItem(rows.get(r));
});
// Shift i podwójne kliknięcie zaznaczałyby też tekst na stronie.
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
    menuNote(plural(items.length, "pozycja", "pozycje", "pozycji")),
    !!(can & SHARE) && item("Udostępnij…", () => shareDialog(items)),
    !!(can & DOWNLOAD) && item("Pobierz", () => downloadAll(items)),
    ...moveItems(items),
    !!(can & EDIT) && item("Przenieś do kosza…", () => removeDialog(items), "red"),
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

/** Dotyk: przytrzymanie zaznacza, a przeciągnięcie bez odrywania palca zaznacza kolejne wiersze. */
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
  // Przy brzegu ekranu lista przewija się sama.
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

// ---- otwieranie plików ----

const viewUrl = path => "/api/view?" + query({ path, link: scope.token });
const isMd = n => /\.(md|markdown|mdown|mkd)$/i.test(n);
/** Tych nie otwieramy jako tekst, choć z bajtów dałoby się coś odczytać. */
const media = n => /\.(mp[34]|m4[av]|mkv|avi|mov|webm|ogg|flac|wav|heic|tiff?|psd)$/i.test(n);
/** Największy plik otwierany w całości; dłuższy tekst pokazujemy we fragmentach tylko do odczytu. */
const WHOLE = 16 << 20;

async function fileView(path) {
  const name = base(path), can = allowed(path), alone = scope.link && !scope.link.folder && scope.link.count === 1;
  document.title = name + " – Broccolino";
  const f = { path, name };
  const line = (...tools) => pathLine(alone ? "" : path, null, ...tools, can & DOWNLOAD && alone && el("a", { class: "button", href: download(path), download: true }, "Pobierz"), !alone && dots(name, () => fileMenu(f).filter(x => x?.textContent !== "Otwórz")));
  if (imageName(name)) return imageView(path, line);
  const file = new Remote(path), head = await file.read(0, 65536);
  const swap = view => { dropEditor(); main.replaceChildren(...view.filter(Boolean)); view.ready?.(); };
  const bytes = () => action("Pokaż bajty", "quiet", () => swap(hexView(file, line)));
  const cannot = text => [line(), empty(el("p", {}, text), el("p", { class: "steps" }, can & DOWNLOAD ? el("a", { class: "button", href: download(path), download: true }, "Pobierz plik") : null, bytes()))];
  /** Tekst wyjęty z czegoś innego, więc bez zapisywania. */
  const extracted = async (b, title, why, back) => {
    const cs = guessCharset(b);
    if (!cs) throw new Error("Tego pliku nie da się pokazać jako tekst.");
    await loadEditor();
    return editorView({ path, name: title, bytes: b, charset: cs, readOnly: true, why, line: (...x) => line(back, ...x) });
  };
  try {
    if (new TextDecoder("latin1").decode(head.subarray(0, 1024)).includes("%PDF-")) return await pdfView(file, head, line);
    if (starts(head, 0xd0, 0xcf, 0x11, 0xe0)) return cannot(officeName(name) ? "Ten dokument jest zabezpieczony hasłem, więc nie da się go tu pokazać." : "To dokument w formacie sprzed 2007 roku. Zapisany w nowym formacie (.docx, .xlsx, .pptx) otworzy się tutaj.");
    if (starts(head, 0x50, 0x4b) && officeName(name)) return await officeView(file, name, line, () => zipView(file, name, line, swap, extracted, bytes).then(swap).catch(failed));
    if (starts(head, 0x50, 0x4b, 3, 4) || starts(head, 0x50, 0x4b, 5, 6)) return await zipView(file, name, line, swap, extracted, bytes);
    if (starts(head, 0x1f, 0x8b) && file.size <= WHOLE) return await extracted(await inflate(await file.all(0, file.size), "gzip", WHOLE), name.replace(/\.t?gz$/i, ""), "Rozpakowano do podglądu.");
  } catch (e) { return cannot(e.message); }
  if (media(name)) return cannot("Tego rodzaju plików nie da się tu wyświetlić.");
  const part = file.size > WHOLE;
  let charset = guessCharset(head, head.length < file.size);
  if (!charset) return hexView(file, line);
  const all = part ? null : head.length === file.size ? head : await file.all(0, file.size);
  if (all) charset = guessCharset(all) || charset;
  await loadEditor();
  if (part) return partsView(file, name, charset, line);
  return editorView({ path, name, bytes: all, charset, rev: file.rev, readOnly: !(can & EDIT), why: !(can & EDIT) && "Tylko do odczytu.", line });
}

/** Ogromny tekst, np. dziennik: po fragmencie, od końca albo od początku. */
async function partsView(file, name, charset, line) {
  const LEN = 2 << 20, pages = Math.ceil(file.size / LEN);
  let n = /\.(log|out|trace)$/i.test(name) ? pages - 1 : 0;
  const make = async () => {
    const step = (label, title, to) => el("button", { type: "button", class: "quiet", title, "aria-label": title, disabled: to < 0 || to >= pages, onclick: () => { n = to; make().then(v => { dropEditor(); main.replaceChildren(...v); v.ready(); }).catch(failed); } }, label);
    const v = editorView({ path: file.path, name, bytes: await file.all(n * LEN, Math.min(LEN, file.size - n * LEN)), charset, readOnly: true, why: "Duży plik: tylko podgląd.", line });
    v.push(el("div", { class: "steps" }, step("«", "Początek pliku", 0), step("‹", "Wcześniejszy fragment", n - 1), el("span", { class: "soft small" }, "fragment " + (n + 1) + " z " + pages), step("›", "Następny fragment", n + 1), step("»", "Koniec pliku", pages - 1)));
    return v;
  };
  return make();
}

/** Zawartość archiwum albo tekst dokumentu, który w środku też jest archiwum. */
async function zipView(file, name, line, swap, extracted, bytes) {
  const items = await zipList(file), inner = /\.docx$/i.test(name) ? "word/document.xml" : /\.od[tsp]$/i.test(name) ? "content.xml" : null;
  const list = () => [line(bytes()), el("p", { class: "soft small" }, "W środku: " + files(items.filter(x => !x.name.endsWith("/")).length) + "."), long(items.filter(x => !x.name.endsWith("/")), x => el("li", {},
    el("span", { class: "name" }, el("button", { type: "button", class: "plain", onclick: async e => {
      e.target.disabled = true;
      try {
        swap(await extracted(await zipRead(file, x), base(x.name), "Plik z archiwum: tylko podgląd.", el("button", { type: "button", class: "quiet", onclick: () => swap(list()) }, "‹ zawartość")));
      } catch (err) { failed(err); }
      e.target.disabled = false;
    } }, x.name)), el("span", { class: "soft small num" }, size(x.size))))];
  const doc = inner && items.find(x => x.name === inner);
  if (!doc) return list();
  const text = documentText(new TextDecoder().decode(await zipRead(file, doc)));
  return extracted(new TextEncoder().encode(text), name + ".txt", "Sam tekst dokumentu, bez wyglądu.", el("button", { type: "button", class: "quiet", onclick: () => swap(list()) }, "Zawartość"));
}

async function imageView(path, line) {
  const dir = parent(path);
  const all = (await api("list", { path: dir || undefined, link: scope.token }).catch(() => [])).filter(f => !f.dir && imageName(f.name)).sort(order).map(f => inside(dir, f.name));
  const i = all.indexOf(path), show = n => { if (all[n]) location.replace(at("plik", all[n])); return !!all[n]; };
  const img = el("img", { src: viewUrl(path), alt: base(path), draggable: "false", onerror: () => img.replaceWith(el("p", { class: "soft" }, "Nie udało się wyświetlić tego obrazu.")) });
  const frame = el("div", { class: "photo", tabindex: "-1" }, img);
  zoomable(frame, img, (by, ask) => ask ? !!all[i + by] : show(i + by));
  const step = (label, n) => el("button", { class: "quiet", type: "button", disabled: !all[n], onclick: () => show(n) }, label);
  const out = [line(), frame, all.length > 1 && el("div", { class: "steps" }, step("‹ poprzedni", i - 1), el("span", { class: "soft small" }, i + 1 + " z " + all.length), step("następny ›", i + 1))];
  out.ready = () => frame.focus({ preventScroll: true });
  return out;
}

// ---- edytor ----

let editorFile = null;
/** Edytor jest duży, więc pobiera się dopiero przy pierwszym otwarciu pliku. */
const loadEditor = () => editorFile ??= new Promise((ok, no) => {
  document.head.append(el("script", { src: "/editor.js?v=2", onload: ok, onerror: () => { editorFile = null; no(new Error("Nie udało się wczytać edytora.")); } }));
});

/** Otwarty edytor; `dirty` mówi, że są w nim niezapisane zmiany. */
let editing = null;
function dropEditor() {
  leaveDoc();
  editing?.close();
  editing = null;
}
addEventListener("beforeunload", e => { if (editing?.dirty) e.preventDefault(); });

/** Przy próbie wyjścia z niezapisanymi zmianami wraca do edytora i pyta. */
function keepEditing() {
  if (!editing?.dirty || location.hash === editing.hash) return false;
  const target = location.hash, e = editing;
  history.pushState(null, "", e.hash);
  popup.hidePopover();
  const leave = () => { e.dirty = false; dialog.close(); location.hash = target || "#/"; };
  openDialog("Zapisać zmiany?", el("p", {}, "W pliku „" + e.name + "” są zmiany, których jeszcze nie zapisano."),
    el("div", { class: "foot" }, closeButton("Wróć do pliku"), action("Odrzuć zmiany", "quiet", leave), action("Zapisz", "", async () => { if (await e.save()) leave(); })));
  return true;
}

function editorView({ path, name, bytes, charset, rev, readOnly, why, line }) {
  let text = decodeAs(bytes, charset), crlf = /\r\n/.test(text), recoded = false;
  const kind = "lang:" + (name.includes(".") ? name.split(".").at(-1).toLowerCase() : name), md = isMd(name), host = el("div", { class: "code" }), page = el("article", { class: "page", tabindex: "0" });
  const state = el("span", { class: "soft small", role: "status" }, why || "");
  const saveButton = action("Zapisz", "", () => self.save());
  const image = src => /^[a-z][a-z0-9+.-]*:|^\/\//i.test(src) ? null : viewUrl(resolve(parent(path), src));
  let editor, timer;
  const draw = () => page.replaceChildren(...Edytor.preview(editor.text(), image));
  const self = {
    name, hash: location.hash, dirty: false,
    close: () => editor?.close(),
    async save(over) {
      if (readOnly) return false;
      const sent = editor.doc();
      let data;
      try { data = encodeAs(editor.text(crlf), charset); } catch (e) { wrongCharset(e.message); return false; }
      state.textContent = "Zapisuję…";
      try {
        const r = await putFile({ path, base: over ?? rev, link: scope.token }, new Blob([data]));
        rev = r.rev;
        recoded = false;
        self.dirty = editor.doc() !== sent; // ktoś mógł pisać dalej w trakcie zapisywania
        saveButton.disabled = !self.dirty;
        state.textContent = "Zapisano o " + new Date().toLocaleTimeString("pl", { timeStyle: "short" });
        return true;
      } catch (e) {
        state.textContent = "Nie zapisano.";
        if (e.code !== 409) { toast(e.message); return false; }
        conflict(e.message);
        return false;
      }
    },
  };
  function wrongCharset(text) {
    state.textContent = "Nie zapisano.";
    openDialog("Nie da się zapisać w tym kodowaniu", el("p", {}, text),
      el("div", { class: "foot" }, closeButton("Wróć do edytora"), action("Zapisz jako UTF-8", "", async () => { charset = "utf-8"; listCharsets(); dialog.close(); await self.save(); })));
  }
  function conflict(text) {
    openDialog("Plik zmienił się w międzyczasie", el("p", {}, text[0].toUpperCase() + text.slice(1) + ". Niczego nie nadpisano, a Twoje zmiany są nadal w edytorze."),
      el("div", { class: "foot" }, closeButton("Wróć do edytora"),
        action("Zapisz jako kopię", "quiet", async () => {
          const r = await putFile({ path, link: scope.token }, new Blob([encodeAs(editor.text(crlf), charset)]));
          self.dirty = false;
          dialog.close();
          toast("Zapisano jako " + base(r.path) + ".");
          await go(at("plik", r.path));
        }),
        action("Zastąp tamtą wersję", "danger", async () => {
          const r = await fetch(viewUrl(path));
          dialog.close();
          if (r.ok) await self.save(Number(r.headers.get("X-Rev"))); else toast("Tego pliku już nie ma. Zapisz go jako kopię.");
        })));
  }
  const tool = (label, title, cmd, cls = "") => el("button", { class: "tool " + cls, type: "button", title, "aria-label": title, onmousedown: e => e.preventDefault(), onclick: () => editor.run(cmd) }, label);
  const tools = el("div", { class: "tools", role: "toolbar", "aria-label": "Narzędzia edytora" },
    !readOnly && [tool("↶", "Cofnij", "undo"), tool("↷", "Ponów", "redo")], tool("szukaj", "Szukaj i zamień (Ctrl+F)", "find"),
    md && !readOnly && [tool("B", "Pogrubienie (Ctrl+B)", "bold", "b"), tool("I", "Kursywa (Ctrl+I)", "italic", "i"), tool("S", "Przekreślenie", "strike", "s"), tool("H", "Nagłówek", "heading", "b"),
      tool("•", "Lista", "list"), tool("1.", "Lista numerowana", "numbers"), tool("☑", "Lista zadań", "task"), tool("„”", "Cytat", "quote"), tool("</>", "Kod", "code"), tool("link", "Odnośnik (Ctrl+K)", "link"), tool("tabela", "Tabela", "table")]);
  const work = el("div", { class: "work" }, host, md && page);
  const modes = [["edit", readOnly ? "Źródło" : "Edycja"], ["both", "Obok siebie"], ["read", "Podgląd"]];
  const tabs = md && el("div", { class: "tabs", role: "group", "aria-label": "Widok" }, modes.map(([m, label]) => el("button", { type: "button", class: "tool " + m, onclick: () => mode(m) }, label)));
  function mode(m) {
    work.dataset.mode = m;
    tools.hidden = m === "read";
    if (tabs) for (const b of tabs.children) b.setAttribute("aria-pressed", b.classList.contains(m));
    if (m !== "edit") draw();
    if (m !== "read" && matchMedia("(hover: hover)").matches) editor.focus();
  }
  // Pasek pod edytorem: miejsce kursora, rodzaj pliku, kodowanie i końce wierszy.
  const touch = () => { if (!self.dirty) { self.dirty = true; saveButton.disabled = false; state.textContent = "Niezapisane zmiany"; } };
  const place = el("span", { class: "place" }), known = localStorage.getItem(kind);
  const guessed = Edytor.guess(name, text), language = known !== null && (known === "" || Edytor.languages.includes(known)) ? known : guessed;
  const option = (value, label, on) => el("option", { value, selected: on }, label);
  const kinds = el("select", { "aria-label": "Rodzaj pliku", title: "Rodzaj pliku", onchange: () => { editor.setLanguage(kinds.value); if (kinds.value === guessed) localStorage.removeItem(kind); else localStorage.setItem(kind, kinds.value); } },
    option("", "Zwykły tekst", !language), Edytor.languages.map(l => option(l, l, l === language)));
  const charsets = el("select", { "aria-label": "Kodowanie", title: "Kodowanie", onchange: () => {
    const [how, cs] = charsets.value.split(":");
    if (how === "read") {
      if (self.dirty && !recoded) toast("Najpierw zapisz albo odrzuć zmiany.");
      else { charset = cs; text = decodeAs(bytes, cs); start(); }
    } else if (cs !== charset) { charset = cs; recoded = true; touch(); }
    listCharsets();
  } });
  const listCharsets = () => charsets.replaceChildren(
    option("now:", charsetName(charset), true),
    el("optgroup", { label: "Odczytaj jako" }, CHARSETS.map(([c, l]) => option("read:" + c, l))),
    readOnly ? "" : el("optgroup", { label: "Zapisuj jako" }, CHARSETS.filter(c => !READ_ONLY.includes(c[0])).map(([c, l]) => option("save:" + c, l))));
  listCharsets();
  const ends = el("select", { "aria-label": "Końce wierszy", title: "Końce wierszy", disabled: readOnly, onchange: () => { crlf = ends.value === "crlf"; touch(); } }, option("lf", "LF", !crlf), option("crlf", "CRLF", crlf));
  let wrap = localStorage.getItem("wrap") !== "0";
  const wraps = el("button", { type: "button", class: "tool", title: "Zawijaj długie wiersze", "aria-pressed": wrap, onclick: () => { wrap = !wrap; localStorage.setItem("wrap", wrap ? "1" : "0"); wraps.setAttribute("aria-pressed", wrap); editor.wrap(wrap); } }, "zawijaj");
  const foot = el("div", { class: "strip foot-strip" }, place, kinds, charsets, ends, wraps);
  const out = [line(state, !readOnly && saveButton), el("div", { class: "editor card" }, el("div", { class: "strip" }, tools, tabs), work, foot)];
  function start() {
    editor?.close();
    const box = el("div", { class: "root" });
    host.replaceChildren(box);
    editor = Edytor.open(box, {
      text: text.replace(/^\ufeff/, ""), name, language: kinds.value, wrap, readOnly, save: () => self.save(),
      moved: (l, c, n) => { place.textContent = "wiersz " + l + ", kolumna " + c + (n ? " · zaznaczono " + n : ""); },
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

/** Obraz zapisany w pliku Markdown względem folderu, w którym ten plik leży. */
function resolve(dir, src) {
  const out = src.startsWith("/") ? [] : dir.split("/").filter(Boolean);
  let clean = src.split(/[?#]/)[0];
  try { clean = decodeURIComponent(clean); } catch { /* znak % w nazwie */ }
  for (const p of clean.split("/")) if (p === "..") out.pop(); else if (p && p !== ".") out.push(p);
  return out.join("/");
}

// ---- nowe pliki ----

function chooseFiles(dir) {
  const i = el("input", { type: "file", multiple: true, onchange: () => send(dir, i.files) });
  i.click();
}

function nameDialog(title, value, label, run, whole) {
  const [row, name] = input("Nazwa", { required: true, value, maxlength: 200, autocomplete: "off", spellcheck: "false" });
  openDialog(title, form(label, async () => { await run(name.value.trim()); }, row), el("div", { class: "foot" }, closeButton("Anuluj")));
  const dot = whole ? 0 : value.lastIndexOf(".");
  name.focus();
  name.setSelectionRange(0, dot > 0 ? dot : value.length);
}

const newFile = (dir, value) => nameDialog("Nowy plik", value, "Utwórz", async name => {
  const r = await putFile({ path: inside(dir, /\./.test(name) ? name : name + value.slice(value.lastIndexOf("."))), link: scope.token }, new Blob([]));
  dialog.close();
  await go(at("plik", r.path));
});

const newMenu = dir => [
  pasteItem(dir),
  el("hr"),
  item("Nowy plik Markdown", () => newFile(dir, "notatka.md")),
  item("Nowy plik tekstowy", () => newFile(dir, "notatka.txt")),
  item("Nowy folder", () => nameDialog("Nowy folder", "Nowy folder", "Utwórz", async name => {
    await api("mkdir", null, { path: inside(dir, name), link: scope.token });
    dialog.close();
    await render();
  })),
  el("hr"),
  item("Wyślij pliki…", () => chooseFiles(dir)),
];

/** Link, który pozwala tylko dodawać pliki. */
const dropBox = () => [empty(el("p", {}, scope.link.from + " prosi o pliki. Możesz je tu wysłać, ale nie zobaczysz, co już jest w folderze."), el("button", { type: "button", onclick: () => chooseFiles("") }, "Wybierz pliki"))];

function lockedGate(token) {
  const [row, pass] = input("Hasło", { type: "password", autocomplete: "off", required: true });
  feel("ok");
  main.replaceChildren(el("div", { class: "card login" }, el("h1", {}, "Ten link wymaga hasła"),
    form("Otwórz", async () => { await api("unlock", null, { link: token, password: pass.value }); await render(); }, row)));
  pass.focus();
}

start();
