"use strict";
// Cutting, copying, pasting, dragging and renaming.

/** What was cut or copied: the items and where from (the `token` of a link or the own files). */
let clip = null;
const howMany = items => items.length === 1 ? T("“{}”", base(items[0].path)) : Tn("{} item|{} items", items.length);
/** The list of things from a link is not a folder: nothing can be added to it or taken from it. */
const loose = path => !!scope.link && !scope.link.folder && !path.includes("/");
const canMove = f => !loose(f.path) && (!!(allowed(f.path) & EDIT) || (!scope.token && info.shares.some(s => !s.mine && s.path === f.path)));
const canCopy = f => !loose(f.path) && !!(allowed(f.path) & DOWNLOAD);
const canPut = dir => !(scope.link && !scope.link.folder && !dir) && !!(allowed(dir) & UPLOAD);
const canPaste = dir => !!clip && clip.token === scope.token && canPut(dir) && !clip.items.some(f => inShare(dir, f));

function keepClip(items, cut) {
  clip = { cut, token: scope.token, items };
  countPicked();
  toast((cut ? T("Cut: ") : T("Copied: ")) + howMany(items) + ". " + (pointer === "mouse" ? T("To paste: Ctrl+V or the right mouse button in the chosen folder.") : T("Open the target folder and choose + → Paste.")));
}
const isCut = path => !!clip && clip.cut && clip.token === scope.token && clip.items.some(f => inShare(path, f));

/** Expanded folders should stay expanded under the new name too. */
function followed(items) {
  for (const [from, to] of items) for (const p of [...opened]) if (inShare(p, { path: from })) { opened.delete(p); opened.add(to + p.slice(from.length)); }
}

/** Moves or copies into a folder, then shows and selects the result. */
async function putInto(dir, items, copy) {
  const { items: done } = await api("paste", null, { paths: items.map(f => f.path), to: dir, copy, link: scope.token });
  if (!copy) followed(done);
  const where = dir ? T("“{}”", base(dir)) : scope.link ? T("“{}”", scope.link.title) : T("the main folder");
  toast(done.length ? (copy ? T("Copied to ") : T("Moved to ")) + where + ": " + howMany(done.map(x => ({ path: x[1] }))) + "." : T("It is already in this place."));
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
/** Ctrl+V: into the selected folder, or where the selected file is; without a selection into the open folder. */
function pasteDir() {
  const v = [...picked.values()], one = v.length === 1 && v[0];
  if (one && one.dir && canPaste(one.path)) return one.path;
  const dirs = new Set(v.map(f => parent(f.path)));
  return dirs.size === 1 ? [...dirs][0] : route().path;
}

const renameDialog = f => nameDialog(T("Rename"), base(f.path), T("Rename"), async name => {
  const { items } = await api("rename", null, { path: f.path, name, link: scope.token });
  const [from, to] = items[0], r = route();
  followed(items);
  dialog.close();
  toast(T("New name: {}.", base(to)));
  if (r.path && inShare(r.path, { path: from })) return go(at(r.tab, to + r.path.slice(from.length)));
  await render();
  const row = shownRows().find(x => rows.get(x).path === to);
  if (row) { setPicked(rows.get(row), true); countPicked(); row.querySelector(".name").focus(); }
}, f.dir);

/** Menu items shared by a file, a folder and a selection. */
const moveItems = items => [
  items.length === 1 && canMove(items[0]) && item(T("Rename…"), () => renameDialog(items[0])),
  items.every(canMove) && item(T("Cut"), () => keepClip(items, true)),
  items.every(canCopy) && item(T("Copy"), () => keepClip(items, false)),
];
const pasteItem = dir => canPaste(dir) && item(T("Paste: {}", howMany(clip.items)), () => paste(dir));

document.addEventListener("keydown", e => {
  if (dialog.open || editing || popup.matches(":popover-open") || e.altKey || e.shiftKey || e.target.closest?.("input, textarea, select") || e.target.shadowRoot) return;
  const items = topOnly([...picked.values()]), key = e.key.toLowerCase();
  if (e.key === "F2" && items.length === 1 && canMove(items[0])) { e.preventDefault(); return renameDialog(items[0]); }
  if (!(e.ctrlKey || e.metaKey)) return;
  if (key === "v" && clip && route().tab === "files") {
    e.preventDefault();
    const dir = pasteDir();
    if (canPaste(dir)) paste(dir).catch(failed); else toast(T("It cannot be pasted here."));
  }
  // Text selected on the page is copied as usual.
  if (!items.length || String(getSelection())) return;
  if (key === "x") { e.preventDefault(); if (items.every(canMove)) keepClip(items, true); else toast(T("You are not allowed to move this.")); }
  if (key === "c") { e.preventDefault(); if (items.every(canCopy)) keepClip(items, false); else toast(T("You are not allowed to copy this.")); }
});

// The right button in an empty place of the file list.
document.addEventListener("contextmenu", e => {
  const t = e.target;
  if (e.defaultPrevented || pointer !== "mouse" || dialog.open || route().tab !== "files" || !(me || scope.page) || (t !== document.body && t !== document.documentElement && !main.contains(t)) || t.closest("a, button, input, .row")) return;
  const dir = route().path;
  if (!canPut(dir)) return;
  e.preventDefault();
  clearPicked();
  openMenu(null, newMenu(dir), { x: e.clientX, y: e.clientY });
});

// ---- dragging ----

let dragged = null, over = null, spring = null;
// With touch, holding is for selecting, so rows can be dragged only with a mouse.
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

/** The folder under the pointer: a folder row, the folder of the file under the pointer, a step of the path or the open folder. */
function dropPlace(e) {
  if (editing || dialog.open || route().tab !== "files" || !(me || scope.page)) return null;
  const r = rowAt(e.target), f = r && rows.get(r), step = e.target.closest?.("nav a[data-dir]");
  if (f?.dir) return { dir: f.path, mark: r, node: r };
  if (f) return { dir: parent(f.path), mark: parent(f.path) === route().path ? main : r.closest("ul").parentNode.querySelector(".row") };
  if (step) return { dir: step.dataset.dir, mark: step };
  return { dir: route().path, mark: main };
}
function dropEffect(e, dir) {
  if (!canPut(dir)) return "none";
  if (!dragged) return "copy"; // files from the computer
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
  // Stopping above a collapsed folder expands it.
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
