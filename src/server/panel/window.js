"use strict";
// Windows opened by the program on a computer: `#/window/CODE/what/path/path…`. The code lets in once. A "-" before
// it means an ordinary tab: the account signed in there goes first.

/** A window with a single thing, e.g. sharing; it closes together with it. */
let solo = null;

async function openWindow() {
  const [, , code, asked = "", ...rest] = location.hash.split("/"), paths = rest.map(decodeURIComponent);
  // Programs from before version 0.6 ask in Polish.
  const what = asked === "wersje" ? "versions" : OLD[asked] || asked;
  const tab = code.startsWith("-"), pages = { changes: "#/changes", shares: "#/shares", trash: "#/trash" };
  if (tab) sessionStorage.removeItem("window"); else sessionStorage.window = "1";
  if (!tab || !(await api("state").catch(() => ({}))).user) {
    try { await api("window", null, { code: tab ? code.slice(1) : code }); } catch (e) {
      document.body.classList.toggle("window", !tab);
      return void main.replaceChildren(empty(el("p", {}, e.message)));
    }
  }
  if (pages[what] || !paths.length) { history.replaceState(null, "", pages[what] || "#/"); return start(); }
  if (tab) {
    history.replaceState(null, "", at("files", parent(paths[0])));
    await start();
    return me ? showSolo(what, paths) : undefined;
  }
  solo = { what, paths };
  history.replaceState(null, "", "#/");
  await start();
}

async function showSolo(what, paths) {
  try {
    if (what === "versions") return await details(paths[0]);
    const lists = new Map(), items = [];
    for (const p of paths) {
      const d = parent(p);
      if (!lists.has(d)) lists.set(d, await api("list", { path: d || undefined }).catch(e => { if (e.code === 404) return []; throw e; }));
      const f = lists.get(d).find(f => f.name.toLowerCase() === base(p).toLowerCase());
      if (!f) throw new Error(T("The server does not have “{}” yet. Wait until the file is synchronized and try again.", base(p)));
      items.push({ ...f, path: inside(d, f.name) });
    }
    await shareDialog(items);
  } catch (e) {
    if (e.message) openDialog(T("It could not be opened"), el("p", {}, e.message), el("div", { class: "foot" }, closeButton()));
  }
}
dialog.addEventListener("close", () => {
  if (!solo) return;
  window.close();
  // An ordinary tab does not let itself be closed; we show the panel in it then.
  setTimeout(() => { solo = null; document.body.classList.remove("solo"); render(); }, 300);
});
