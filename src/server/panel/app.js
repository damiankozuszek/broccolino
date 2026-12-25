"use strict";
const $ = id => document.getElementById(id);
const main = $("main"), dialog = $("dialog");

// Nazwy plików trafiają na stronę wyłącznie jako tekst, nigdy jako HTML.
function el(tag, props = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else if (k === "class") e.className = v;
    else if (v !== undefined && v !== false) e.setAttribute(k, v === true ? "" : v);
  }
  e.append(...kids.flat().filter(k => k !== null && k !== undefined && k !== false));
  return e;
}

/** Mały brokuł ze znaków; mina mówi, co się dzieje. */
const moods = { ok: ["^ ^", "u", "\\/"], sleep: ["- -", "_", "||"], warn: ["O O", "~", "/\\"], bad: ["x x", "^", "/\\"] };
function face(mood) {
  const [eyes, mouth, [l, r]] = moods[mood];
  return el("pre", { class: "face " + mood, "aria-hidden": "true" },
    el("span", { class: "crown" }, "   .oOOOo.   \n .oO0OOO0Oo. \n(O0OOO0OOO0O)\n"),
    el("span", { class: "stem" }, " `~|     |~` \n  " + l + "| " + eyes + " |" + r + "  \n   |  " + mouth + "  |   \n   '-----'   "));
}
const empty = (mood, ...kids) => el("div", { class: "card empty" }, face(mood), el("div", {}, ...kids));
$("mark").append(face("ok"));

class ApiError extends Error {
  constructor(code, text) { super(text); this.code = code; }
}

async function api(path, args, body) {
  const url = "/api/" + path + (args ? "?" + query(args) : "");
  let r;
  try {
    r = await fetch(url, body ? { method: "POST", headers: { "X-Broccolino": "1" }, body: JSON.stringify(body) } : {});
  } catch {
    throw new ApiError(0, "Serwer nie odpowiada. Sprawdź połączenie i spróbuj ponownie.");
  }
  const v = await r.json().catch(() => ({}));
  if (r.status === 401) { signIn(); throw new ApiError(401, ""); }
  if (!r.ok) throw new ApiError(r.status, v.error || "Błąd serwera " + r.status);
  return v;
}
// Bez URLSearchParams: ono zapisuje spację jako „+”.
const query = a => Object.entries(a).filter(x => x[1] !== undefined).map(([k, v]) => k + "=" + encodeURIComponent(v)).join("&");

const plural = (n, one, few, many) => {
  const d = n % 10, h = n % 100;
  return n.toLocaleString("pl") + " " + (n === 1 ? one : d >= 2 && d <= 4 && (h < 12 || h > 14) ? few : many);
};
const files = n => plural(n, "plik", "pliki", "plików");
function size(b) {
  if (b < 1000) return b + " B";
  for (const u of ["KB", "MB", "GB", "TB"]) {
    b /= 1000;
    if (b < 999.5 || u === "TB") return b.toLocaleString("pl", { maximumFractionDigits: b < 10 ? 1 : 0 }) + " " + u;
  }
}
const date = t => new Date(t * 1000).toLocaleString("pl", { dateStyle: "medium", timeStyle: "short" });
function ago(t) {
  const s = Date.now() / 1000 - t;
  if (s < 60) return "przed chwilą";
  if (s < 3600) return Math.floor(s / 60) + " min temu";
  if (s < 86400) return Math.floor(s / 3600) + " godz. temu";
  return date(t);
}
const base = p => p.slice(p.lastIndexOf("/") + 1);
const parent = p => p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "";
const daysLeft = (v, keep) => Math.max(0, Math.floor((v.until + keep - Date.now() / 1000) / 86400));
const download = (lib, path, rev) => "/api/download?" + query({ lib, path, rev });

let toastTimer;
function toast(text) {
  $("toast").textContent = text;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => $("toast").textContent = "", 6000);
}
const failed = e => { if (e.message) toast(e.message); };

/** Przycisk, którego nie da się nacisnąć drugi raz, zanim skończy się pierwsza akcja. */
function action(label, cls, run) {
  const b = el("button", { class: cls, type: "button" }, label);
  b.addEventListener("click", async () => {
    b.disabled = true;
    try { await run(); } catch (e) { failed(e); } finally { b.disabled = false; }
  });
  return b;
}

function openDialog(title, ...body) {
  dialog.replaceChildren(el("h2", { id: "dialog-title" }, title), ...body);
  if (!dialog.open) dialog.showModal();
}
const closeButton = (label = "Zamknij") => el("button", { class: "quiet", type: "button", onclick: () => dialog.close() }, label);
dialog.addEventListener("click", e => { if (e.target === dialog) dialog.close(); });

// ---- motyw ----

const root = document.documentElement;
const themeLabel = () => $("theme").textContent = root.dataset.theme === "light" ? "Ciemny motyw" : "Jasny motyw";
$("theme").addEventListener("click", () => {
  root.dataset.theme = root.dataset.theme === "light" ? "dark" : "light";
  try { localStorage.setItem("theme", root.dataset.theme); } catch { /* wybór zadziała do odświeżenia strony */ }
  themeLabel();
});
themeLabel();

// ---- drzewo folderów ----

/** Gałąź drzewa. Podfoldery wczytuje dopiero przy rozwinięciu. */
class Branch {
  constructor(lib, name, path) {
    Object.assign(this, { lib, name, path, kids: new Map(), known: false });
    this.list = el("ul", { hidden: true });
    this.toggle = el("button", { type: "button", onclick: () => this.open(this.list.hidden).catch(failed) });
    this.link = el("a", { href: at(lib, "pliki", path) }, name);
    this.item = el("li", {}, el("div", { class: "node" }, this.toggle, this.link), this.list);
    this.draw();
  }
  draw() {
    const open = !this.list.hidden;
    this.toggle.textContent = open ? "−" : "+";
    this.toggle.className = this.known && !this.kids.size ? "leaf" : "";
    this.toggle.setAttribute("aria-expanded", open);
    this.toggle.setAttribute("aria-label", (open ? "Zwiń " : "Rozwiń ") + this.name);
  }
  async open(yes) {
    // Każde rozwinięcie pyta serwer od nowa, więc drzewo nie pokazuje dawno usuniętych folderów.
    if (yes) this.fill(await api("list", { lib: this.lib, path: this.path }));
    this.list.hidden = !yes || !this.kids.size;
    this.draw();
  }
  fill(items) {
    grow(this.list, this.kids, items.filter(i => i.dir).map(i => [i.name, i.name]),
      name => new Branch(this.lib, name, this.path ? this.path + "/" + name : name));
    this.known = true;
    if (!this.kids.size) this.list.hidden = true;
    this.draw();
  }
}

/** Dopasowuje gałęzie do listy z serwera; te, które zostają, zachowują swoje rozwinięcie. */
function grow(list, kids, wanted, make) {
  const keys = new Set(wanted.map(w => w[0]));
  for (const [k, n] of kids) if (!keys.has(k)) { n.item.remove(); kids.delete(k); }
  let added = false;
  for (const [k, name] of wanted) if (!kids.has(k)) { kids.set(k, make(name, k)); added = true; }
  if (added) list.append(...[...kids.values()].sort((a, b) => a.name.localeCompare(b.name, "pl", { numeric: true })).map(n => n.item));
}

const tops = new Map();
const plant = o => grow($("tree"), tops, o.libraries.map(l => [l.id, l.name]), (name, id) => new Branch(id, name, ""));
function uproot() {
  tops.clear();
  $("tree").replaceChildren();
  $("side").hidden = true;
}

/** Rozwija drzewo do oglądanego folderu i zaznacza go. */
async function reveal(id, path, mine) {
  let n = tops.get(id);
  const parts = path ? path.split("/") : [];
  for (const p of parts) {
    if (!n) break;
    if (n.list.hidden || !n.kids.has(p)) await n.open(true);
    if (mine !== turn) return;
    n = n.kids.get(p);
  }
  for (const a of $("tree").querySelectorAll("[aria-current]")) a.removeAttribute("aria-current");
  if (!n) return;
  n.link.setAttribute("aria-current", "page");
  n.item.firstChild.scrollIntoView({ block: "nearest" });
  await n.open(true);
}

function drawer(open) {
  $("side").classList.toggle("open", open);
  $("side-open").setAttribute("aria-expanded", open);
}
$("side-open").addEventListener("click", () => drawer(!$("side").classList.contains("open")));

// ---- logowanie ----

async function signIn(reset) {
  dialog.close();
  $("top").hidden = true;
  uproot();
  let st;
  try { st = await api("state"); } catch (e) { return void main.replaceChildren(empty("bad", el("p", {}, e.message), action("Spróbuj ponownie", "", start))); }
  if (st.login) return start();
  const setup = !st.configured || reset;
  const err = el("p", { class: "error", role: "alert" });
  const key = el("input", { type: "password", autocomplete: "off", spellcheck: "false", required: true });
  const pass = el("input", { type: "password", autocomplete: setup ? "new-password" : "current-password", minlength: setup ? 10 : false, required: true });
  const send = el("button", { type: "submit" }, setup ? "Ustaw hasło" : "Zaloguj");
  main.replaceChildren(el("div", { class: "gate" }, $("big").content.cloneNode(true), el("form", {
    class: "card login",
    onsubmit: async e => {
      e.preventDefault();
      send.disabled = true;
      err.textContent = "";
      try {
        await api(setup ? "setup" : "login", null, setup ? { key: key.value.trim(), password: pass.value } : { password: pass.value });
        await start();
      } catch (x) { err.textContent = x.message; } finally { send.disabled = false; }
    },
  },
    el("p", { class: "word" }, "broccolino"),
    el("h1", {}, setup ? "Ustaw hasło panelu" : "Zaloguj się"),
    setup && el("p", { class: "soft" }, "Potwierdź kluczem dostępu z pliku key.txt, że to Twój serwer. Potem wystarczy hasło."),
    setup && el("label", {}, "Klucz dostępu", key),
    el("label", {}, setup ? "Nowe hasło (co najmniej 10 znaków)" : "Hasło", pass),
    err, send,
    st.configured && el("button", { type: "button", class: "quiet", onclick: () => signIn(!reset) }, reset ? "Wróć do logowania" : "Nie pamiętam hasła"),
  )));
  (setup ? key : pass).focus();
}

$("logout").addEventListener("click", async () => { try { await api("logout", null, {}); } catch (e) { failed(e); } signIn(); });

// ---- widoki ----

const at = (id, tab, path = "") => "#/" + id + "/" + tab + (path ? "/" + path.split("/").map(encodeURIComponent).join("/") : "");

async function home() {
  const o = await api("overview");
  plant(o);
  document.title = "Broccolino";
  const n = new Set(o.libraries.flatMap(l => l.devices)).size;
  const hello = [face(o.libraries.length && !n ? "sleep" : "ok"), el("div", {},
    el("h1", {}, "Pliki"),
    el("p", {}, n ? "Połączone urządzenia: " + n + "." : "Żadne urządzenie nie jest teraz połączone."),
    el("p", { class: "soft small" }, "Dane na dysku serwera: " + size(o.disk) + ", razem z koszem i poprzednimi wersjami."))];
  return [
    el("div", { class: "hello" }, hello),
    o.libraries.length ? el("div", { class: "card" }, el("table", {},
      el("thead", {}, el("tr", {}, el("th", {}, "folder"), el("th", { class: "wide" }, "pliki"), el("th", {}, "rozmiar"),
        el("th", { class: "wide" }, "połączone"), el("th", {}, "zmiana"))),
      el("tbody", {}, o.libraries.map(l => el("tr", {},
        el("td", {}, el("a", { href: at(l.id, "pliki") }, l.name),
          l.devices.length > 0 && el("span", { class: "sub soft small" }, "połączone: " + l.devices.join(", "))),
        el("td", { class: "num wide" }, l.files.toLocaleString("pl")),
        el("td", { class: "num" }, size(l.bytes)),
        el("td", { class: "wide" + (l.devices.length ? "" : " soft") }, l.devices.join(", ") || "brak"),
        el("td", {}, l.last ? ago(l.last.time) : "brak", l.last && el("div", { class: "soft small" }, l.last.device)),
      ))))) : el("div", { class: "card empty" }, "Nie ma jeszcze żadnego folderu. Pojawi się, gdy połączysz pierwszy poleceniem broc init."),
  ];
}

const tabs = [["pliki", "Pliki"], ["zmiany", "Ostatnie zmiany"], ["kosz", "Kosz"], ["ustawienia", "Ustawienia"]];

async function library(id, tab, path) {
  const o = await api("overview"), lib = o.libraries.find(l => l.id === id);
  plant(o);
  if (!lib) return [el("h1", {}, "Nie ma takiego folderu"), el("p", {}, el("a", { href: "#/" }, "Wróć do wszystkich plików"))];
  document.title = (path ? base(path) : lib.name) + " – Broccolino";
  const parts = path ? path.split("/") : [];
  const crumbs = [el("a", { href: "#/" }, "Pliki"), " / ", parts.length ? el("a", { href: at(id, "pliki") }, lib.name) : lib.name,
    ...parts.flatMap((p, i) => [" / ", i === parts.length - 1 ? p : el("a", { href: at(id, "pliki", parts.slice(0, i + 1).join("/")) }, p)])];
  const view = { pliki: filesView, zmiany: recentView, kosz: trashView, ustawienia: settingsView }[tab] || filesView;
  return [
    el("p", { class: "crumbs small" }, crumbs),
    el("h1", {}, path ? base(path) : lib.name),
    // Historia, kosz i ustawienia dotyczą całego folderu głównego, więc w podfolderach nie ma tych zakładek.
    !path && el("nav", { class: "tabs", "aria-label": "Widok folderu" }, tabs.map(([t, n]) => el("a", { href: at(id, t), "aria-current": t === tab && "page" }, n))),
    ...await view(lib, path, o),
  ];
}

const order = (a, b) => b.dir - a.dir || a.name.localeCompare(b.name, "pl", { numeric: true });

async function filesView(lib, path) {
  let items;
  try { items = await api("list", { lib: lib.id, path }); }
  catch (e) {
    if (e.code !== 404) throw e;
    return [empty("warn", "Tego folderu już nie ma. ", el("a", { href: at(lib.id, "pliki") }, "Pokaż folder " + lib.name))];
  }
  const full = n => path ? path + "/" + n : n;
  if (!items.length) return [empty("ok", "Ten folder jest pusty.")];
  items.sort(order);
  return [long(items, f => el("li", {},
    el("span", { class: "name" },
      f.dir ? el("a", { class: "link dir", href: at(lib.id, "pliki", full(f.name)) }, f.name + "/")
        : el("button", { class: "link", type: "button", onclick: () => details(lib, full(f.name)).catch(failed) }, f.name)),
    el("span", { class: "soft small num" }, f.dir ? "" : size(f.size)),
    el("span", { class: "soft small num wide" }, f.dir ? "" : date(f.time)),
  ))];
}

/** Długa lista po 500 wierszy, żeby przeglądarka nie stanęła na folderze z tysiącami plików. */
function long(items, row) {
  const list = el("ul", { class: "card rows" }), box = el("div", {}, list);
  let n = 0;
  const more = el("p", {}, action("Pokaż więcej", "quiet", () => add()));
  function add() {
    list.append(...items.slice(n, n += 500).map(row));
    if (n < items.length) box.append(more); else more.remove();
  }
  add();
  return box;
}

async function details(lib, path) {
  const v = await api("versions", { lib: lib.id, path });
  openDialog(base(path),
    el("p", { class: "soft small" }, "Poprzednie wersje są przechowywane " + plural(Math.round(v.keep / 86400), "dzień", "dni", "dni") + "."),
    el("ul", { class: "rows" }, v.items.map(x => el("li", {},
      el("span", { class: "name" }, date(x.time), x.until === null && el("strong", {}, " – obecna"),
        el("span", { class: "sub soft small" }, size(x.size) + ", " + x.device + (x.path === path ? "" : ", wtedy: " + x.path))),
      el("span", { class: "actions" },
        el("a", { class: "button quiet", href: download(lib.id, path, x.until === null ? undefined : x.rev), download: true }, "Pobierz"),
        x.until !== null && action("Przywróć", "quiet", async () => {
          await api("restore", null, { lib: lib.id, path, rev: x.rev });
          dialog.close();
          toast("Przywrócono wersję z " + date(x.time) + ". Trafi na wszystkie urządzenia.");
          await render();
        })),
    ))),
    el("div", { class: "foot" }, closeButton()));
}

async function recentView(lib) {
  const items = await api("recent", { lib: lib.id });
  if (!items.length) return [empty("sleep", "Nie było jeszcze żadnych zmian.")];
  return [long(items, r => el("li", {},
    el("span", { class: "name" }, r.path,
      el("span", { class: "sub soft small" }, (r.size === null ? "usunięto" : r.from ? "przeniesiono z: " + r.from : "zapisano, " + size(r.size)) + " · " + r.device)),
    el("span", { class: "soft small num" }, ago(r.time)),
  ))];
}

async function trashView(lib) {
  const t = await api("trash", { lib: lib.id });
  if (!t.items.length) return [empty("ok", "Kosz jest pusty.")];
  const total = t.items.reduce((a, v) => a + v.size, 0);
  const restore = async path => {
    const r = await api("restore", null, { lib: lib.id, path });
    toast("Przywrócono: " + files(r.count) + ". Trafią na wszystkie urządzenia.");
    await render();
  };
  // Pliki z tego samego folderu razem, żeby dało się przywrócić cały folder.
  const groups = new Map();
  for (const v of t.items) {
    const d = parent(v.path);
    if (!groups.has(d)) groups.set(d, []);
    groups.get(d).push(v);
  }
  return [
    el("div", { class: "bar" },
      el("p", { class: "soft" }, files(t.items.length) + ", " + size(total) + ". Usunięte pliki znikają po " + plural(Math.round(t.keep / 86400), "dniu", "dniach", "dniach") + "."),
      action("Opróżnij kosz", "quiet", () => openDialog("Opróżnić kosz?",
        el("p", {}, "Z serwera znikną na zawsze: " + files(t.items.length) + " (" + size(total) + "). Tego nie da się cofnąć."),
        el("div", { class: "foot" }, closeButton("Anuluj"), action("Usuń na zawsze", "danger", async () => {
          const r = await api("empty_trash", null, { lib: lib.id });
          dialog.close();
          toast("Usunięto z kosza: " + files(r.count) + ".");
          await render();
        }))))),
    ...[...groups].sort((a, b) => a[0].localeCompare(b[0], "pl", { numeric: true })).slice(0, 200).map(([dir, list]) => el("section", {},
      dir && el("div", { class: "bar" }, el("h2", { class: "name" }, dir), action("Przywróć folder", "quiet", () => restore(dir))),
      long(list, v => el("li", {},
        el("span", { class: "name" }, base(v.path), el("span", { class: "sub soft small" }, "usunięto " + date(v.until) + " · zniknie za " + plural(daysLeft(v, t.keep), "dzień", "dni", "dni"))),
        el("span", { class: "soft small num wide" }, size(v.size)),
        action("Przywróć", "quiet", () => restore(v.path)),
      )))),
    groups.size > 200 && el("p", { class: "soft" }, "Pokazuję 200 z " + groups.size + " folderów."),
  ];
}

async function settingsView(lib) {
  const name = el("input", { autocomplete: "off", "aria-label": "Nazwa folderu" });
  const del = action("Usuń z serwera", "danger", async () => {
    await api("delete_library", null, { lib: lib.id, name: name.value });
    dialog.close();
    toast("Usunięto z serwera folder " + lib.name + ".");
    location.hash = "#/";
  });
  del.disabled = true;
  name.addEventListener("input", () => del.disabled = name.value !== lib.name);
  return [el("section", { class: "card login" }, el("h2", {}, "Usuwanie folderu z serwera"),
    el("p", {}, "Usuwa z serwera cały folder " + lib.name + " razem z koszem i historią. Pliki na urządzeniach zostają, ale przestają się synchronizować."),
    lib.devices.length > 0 && el("p", { class: "error" }, "Teraz połączone: " + lib.devices.join(", ") + ". Najpierw wyłącz na nich synchronizację."),
    action("Usuń z serwera…", "quiet", () => openDialog("Usunąć z serwera folder „" + lib.name + "”?",
      el("p", {}, "Z serwera znikną na zawsze: " + files(lib.files) + " (" + size(lib.bytes) + "), kosz i historia. Tego nie da się cofnąć."),
      el("label", {}, "Przepisz nazwę, aby potwierdzić: " + lib.name, name),
      el("div", { class: "foot" }, closeButton("Anuluj"), del))))];
}

// ---- nawigacja ----

let turn = 0;
async function render() {
  const mine = ++turn;
  const [id, tab, ...rest] = location.hash.replace(/^#\//, "").split("/");
  let view;
  try {
    view = id ? await library(Number(id), tab || "pliki", rest.map(decodeURIComponent).join("/")) : await home();
  } catch (e) {
    if (e.code === 401) return;
    view = [empty("bad", el("p", {}, e.message), action("Spróbuj ponownie", "", render))];
  }
  // Wolniejsza odpowiedź na poprzednie kliknięcie nie może zastąpić nowszego widoku.
  if (mine !== turn) return;
  main.replaceChildren(...view.filter(Boolean));
  // Drzewo jest dodatkiem: gdy się nie wczyta, lista plików i tak działa.
  reveal(Number(id), !tab || tab === "pliki" ? rest.map(decodeURIComponent).join("/") : "", mine).catch(() => {});
}

async function start() {
  let st;
  try { st = await api("state"); } catch { return signIn(); }
  if (!st.login) return signIn();
  $("top").hidden = $("side").hidden = false;
  $("top").querySelector(".brand").title = "Wersja " + st.version;
  await render();
}
window.addEventListener("hashchange", () => { dialog.close(); drawer(false); render(); window.scrollTo(0, 0); });
start();
