"use strict";
// Okna otwierane przez program na komputerze: `#/okno/KOD/co/ścieżka/ścieżka…`.
// Kod wpuszcza raz. „-” przed nim oznacza zwykłą kartę: zalogowane w niej konto ma pierwszeństwo.

/** Okno z jedną rzeczą, np. udostępnianiem; zamyka się razem z nią. */
let solo = null;

async function openWindow() {
  const [, , code, what = "", ...rest] = location.hash.split("/"), paths = rest.map(decodeURIComponent);
  const tab = code.startsWith("-"), pages = { zmiany: "#/zmiany", udostepnione: "#/udostepnione", kosz: "#/kosz" };
  if (tab) sessionStorage.removeItem("window"); else sessionStorage.window = "1";
  if (!tab || !(await api("state").catch(() => ({}))).user) {
    try { await api("window", null, { code: tab ? code.slice(1) : code }); } catch (e) {
      document.body.classList.toggle("window", !tab);
      return void main.replaceChildren(empty(el("p", {}, e.message)));
    }
  }
  if (pages[what] || !paths.length) { history.replaceState(null, "", pages[what] || "#/"); return start(); }
  if (tab) {
    history.replaceState(null, "", at("pliki", parent(paths[0])));
    await start();
    return me ? showSolo(what, paths) : undefined;
  }
  solo = { what, paths };
  history.replaceState(null, "", "#/");
  await start();
}

async function showSolo(what, paths) {
  try {
    if (what === "wersje") return await details(paths[0]);
    const lists = new Map(), items = [];
    for (const p of paths) {
      const d = parent(p);
      if (!lists.has(d)) lists.set(d, await api("list", { path: d || undefined }).catch(e => { if (e.code === 404) return []; throw e; }));
      const f = lists.get(d).find(f => f.name.toLowerCase() === base(p).toLowerCase());
      if (!f) throw new Error("Serwer nie ma jeszcze „" + base(p) + "”. Poczekaj, aż plik się zsynchronizuje, i spróbuj ponownie.");
      items.push({ ...f, path: inside(d, f.name) });
    }
    await shareDialog(items);
  } catch (e) {
    if (e.message) openDialog("Nie udało się otworzyć", el("p", {}, e.message), el("div", { class: "foot" }, closeButton()));
  }
}
dialog.addEventListener("close", () => {
  if (!solo) return;
  window.close();
  // Zwykła karta nie pozwala się zamknąć; pokazujemy w niej wtedy panel.
  setTimeout(() => { solo = null; document.body.classList.remove("solo"); render(); }, 300);
});
