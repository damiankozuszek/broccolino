"use strict";
// Wycinanie, kopiowanie, wklejanie, przeciąganie i zmiana nazwy.

/** Co wycięto albo skopiowano: pozycje i skąd (`token` linku albo własne pliki). */
let clip = null;
const howMany = items => items.length === 1 ? "„" + base(items[0].path) + "”" : plural(items.length, "pozycja", "pozycje", "pozycji");
/** Lista rzeczy z linku to nie folder: niczego się do niej nie doda ani z niej nie zabierze. */
const loose = path => !!scope.link && !scope.link.folder && !path.includes("/");
const canMove = f => !loose(f.path) && (!!(allowed(f.path) & EDIT) || (!scope.token && info.shares.some(s => !s.mine && s.path === f.path)));
const canCopy = f => !loose(f.path) && !!(allowed(f.path) & DOWNLOAD);
const canPut = dir => !(scope.link && !scope.link.folder && !dir) && !!(allowed(dir) & UPLOAD);
const canPaste = dir => !!clip && clip.token === scope.token && canPut(dir) && !clip.items.some(f => inShare(dir, f));

function keepClip(items, cut) {
  clip = { cut, token: scope.token, items };
  countPicked();
  toast((cut ? "Wycięto: " : "Skopiowano: ") + howMany(items) + ". " + (pointer === "mouse" ? "Wklejanie: Ctrl+V albo prawy przycisk myszy w wybranym folderze." : "Otwórz folder docelowy i wybierz + → Wklej."));
}
const isCut = path => !!clip && clip.cut && clip.token === scope.token && clip.items.some(f => inShare(path, f));

/** Rozwinięte foldery mają zostać rozwinięte także pod nową nazwą. */
function followed(items) {
  for (const [from, to] of items) for (const p of [...opened]) if (inShare(p, { path: from })) { opened.delete(p); opened.add(to + p.slice(from.length)); }
}

/** Przenosi albo kopiuje do folderu, a potem pokazuje i zaznacza wynik. */
async function putInto(dir, items, copy) {
  const { items: done } = await api("paste", null, { paths: items.map(f => f.path), to: dir, copy, link: scope.token });
  if (!copy) followed(done);
  const where = dir ? "„" + base(dir) + "”" : scope.link ? "„" + scope.link.title + "”" : "głównego folderu";
  toast(done.length ? (copy ? "Skopiowano do " : "Przeniesiono do ") + where + ": " + howMany(done.map(x => ({ path: x[1] }))) + "." : "To już jest w tym miejscu.");
  const here = route().path;
  if (dir !== here && inShare(dir, { path: here }) || !here && dir) for (let p = dir; p !== here; p = parent(p)) opened.add(p);
  await render();
  const now = new Set(done.map(x => x[1]));
  for (const r of shownRows()) if (now.has(rows.get(r).path)) setPicked(rows.get(r), true);
  countPicked();
}
async function paste(dir) {
  const { items, cut } = clip;
  if (cut) clip = null;
  try { await putInto(dir, items, !cut); } catch (e) { if (cut) clip = { items, cut, token: scope.token }; throw e; }
}
/** Ctrl+V: do zaznaczonego folderu albo tam, gdzie leży zaznaczony plik; bez zaznaczenia do otwartego folderu. */
function pasteDir() {
  const v = [...picked.values()], one = v.length === 1 && v[0];
  if (one && one.dir && canPaste(one.path)) return one.path;
  const dirs = new Set(v.map(f => parent(f.path)));
  return dirs.size === 1 ? [...dirs][0] : route().path;
}

const renameDialog = f => nameDialog("Zmień nazwę", base(f.path), "Zmień nazwę", async name => {
  const { items } = await api("rename", null, { path: f.path, name, link: scope.token });
  const [from, to] = items[0], r = route();
  followed(items);
  dialog.close();
  toast("Nowa nazwa: " + base(to) + ".");
  if (r.path && inShare(r.path, { path: from })) return go(at(r.tab, to + r.path.slice(from.length)));
  await render();
  const row = shownRows().find(x => rows.get(x).path === to);
  if (row) { setPicked(rows.get(row), true); countPicked(); row.querySelector(".name").focus(); }
}, f.dir);

/** Wspólne pozycje menu pliku, folderu i zaznaczenia. */
const moveItems = items => [
  items.length === 1 && canMove(items[0]) && item("Zmień nazwę…", () => renameDialog(items[0])),
  items.every(canMove) && item("Wytnij", () => keepClip(items, true)),
  items.every(canCopy) && item("Kopiuj", () => keepClip(items, false)),
];
const pasteItem = dir => canPaste(dir) && item("Wklej: " + howMany(clip.items), () => paste(dir));

document.addEventListener("keydown", e => {
  if (dialog.open || editing || popup.matches(":popover-open") || e.altKey || e.shiftKey || e.target.closest?.("input, textarea, select") || e.target.shadowRoot) return;
  const items = topOnly([...picked.values()]), key = e.key.toLowerCase();
  if (e.key === "F2" && items.length === 1 && canMove(items[0])) { e.preventDefault(); return renameDialog(items[0]); }
  if (!(e.ctrlKey || e.metaKey)) return;
  if (key === "v" && clip && route().tab === "pliki") {
    e.preventDefault();
    const dir = pasteDir();
    if (canPaste(dir)) paste(dir).catch(failed); else toast("Tutaj nie można tego wkleić.");
  }
  // Zaznaczony na stronie tekst kopiuje się zwyczajnie.
  if (!items.length || String(getSelection())) return;
  if (key === "x") { e.preventDefault(); if (items.every(canMove)) keepClip(items, true); else toast("Nie masz prawa tego przenieść."); }
  if (key === "c") { e.preventDefault(); if (items.every(canCopy)) keepClip(items, false); else toast("Nie masz prawa tego skopiować."); }
});

// Prawy przycisk w pustym miejscu listy plików.
document.addEventListener("contextmenu", e => {
  const t = e.target;
  if (e.defaultPrevented || pointer !== "mouse" || dialog.open || route().tab !== "pliki" || !(me || scope.page) || (t !== document.body && t !== document.documentElement && !main.contains(t)) || t.closest("a, button, input, .row")) return;
  const dir = route().path;
  if (!canPut(dir)) return;
  e.preventDefault();
  clearPicked();
  openMenu(null, newMenu(dir), { x: e.clientX, y: e.clientY });
});

// ---- przeciąganie ----

let dragged = null, over = null, spring = null;
// Na dotyku przytrzymanie służy do zaznaczania, więc wiersze dają się ciągnąć tylko myszą.
main.addEventListener("pointerdown", e => { const r = rowAt(e.target); if (r) r.draggable = e.pointerType === "mouse"; });
main.addEventListener("dragstart", e => {
  const r = rowAt(e.target);
  if (!r) return;
  const f = rows.get(r);
  if (!picked.has(f.path)) pickLikeWindows(f, {});
  const items = topOnly([...picked.values()]), move = items.every(canMove), copy = items.every(canCopy);
  if (!move && !copy) return e.preventDefault();
  dragged = { items, move, copy };
  e.dataTransfer.effectAllowed = move && copy ? "copyMove" : move ? "move" : "copy";
  e.dataTransfer.setData("application/x-broccolino", "1");
  const ghost = $("ghost");
  ghost.textContent = items.length === 1 ? base(items[0].path) : howMany(items);
  e.dataTransfer.setDragImage(ghost, -14, -10);
});

/** Folder pod kursorem: wiersz folderu, folder pliku pod kursorem, element ścieżki albo otwarty folder. */
function dropPlace(e) {
  if (editing || dialog.open || route().tab !== "pliki" || !(me || scope.page)) return null;
  const r = rowAt(e.target), f = r && rows.get(r), step = e.target.closest?.("nav a[data-dir]");
  if (f?.dir) return { dir: f.path, mark: r, node: r };
  if (f) return { dir: parent(f.path), mark: parent(f.path) === route().path ? main : r.closest("ul").parentNode.querySelector(".row") };
  if (step) return { dir: step.dataset.dir, mark: step };
  return { dir: route().path, mark: main };
}
function dropEffect(e, dir) {
  if (!canPut(dir)) return "none";
  if (!dragged) return "copy"; // pliki z komputera
  if (dragged.items.some(f => inShare(dir, f))) return "none";
  const copy = dragged.copy && (e.ctrlKey || !dragged.move);
  return copy ? "copy" : dragged.items.every(f => parent(f.path) === dir) ? "none" : "move";
}
function markDrop(node) {
  if (over === node) return;
  over?.classList.remove("drop");
  over = node;
  over?.classList.add("drop");
  clearTimeout(spring);
}
const ours = e => !!dragged || !!e.dataTransfer?.types.includes("Files");
addEventListener("dragover", e => {
  if (!ours(e)) return;
  e.preventDefault();
  const to = dropPlace(e), effect = to ? dropEffect(e, to.dir) : "none";
  e.dataTransfer.dropEffect = effect;
  const old = over;
  markDrop(effect === "none" ? null : to.mark);
  // Zatrzymanie się nad zwiniętym folderem rozwija go.
  if (over && over !== old && to.node && !opened.has(to.dir)) spring = setTimeout(() => to.node.querySelector("button.arrow")?.click(), 800);
});
addEventListener("dragleave", e => { if (!e.relatedTarget) markDrop(null); });
addEventListener("dragend", () => { dragged = null; markDrop(null); });
addEventListener("drop", e => {
  if (!ours(e)) return;
  e.preventDefault();
  const to = dropPlace(e), effect = to ? dropEffect(e, to.dir) : "none", mine = dragged;
  dragged = null;
  markDrop(null);
  if (effect === "none") return;
  if (mine) putInto(to.dir, mine.items, effect === "copy").catch(failed);
  else if (e.dataTransfer.files.length) send(to.dir, e.dataTransfer.files);
});
