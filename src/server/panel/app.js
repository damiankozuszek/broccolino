"use strict";
const $ = id => document.getElementById(id);
const main = $("main"), dialog = $("dialog");

// Nazwy plików trafiają na stronę wyłącznie jako tekst, nigdy jako HTML.
function el(tag, props = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else if (k === "class") e.className = v;
    else if (v !== undefined && v !== null && v !== false) e.setAttribute(k, v === true ? "" : v);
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
  if (r.status === 401) { me = null; signIn(); throw new ApiError(401, ""); }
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
const download = (path, rev) => "/api/download?" + query({ path, rev });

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
  dialog.replaceChildren(el("h2", { id: "dialog-title" }, title), ...body.filter(Boolean));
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
  constructor(name, path) {
    Object.assign(this, { name, path, kids: new Map(), known: false });
    this.list = el("ul", { hidden: true });
    this.toggle = el("button", { type: "button", onclick: () => this.open(this.list.hidden).catch(failed) });
    this.link = el("a", { href: at("pliki", path) }, name);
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
    if (yes) this.fill(await api("list", { path: this.path }));
    this.list.hidden = !yes || !this.kids.size;
    this.draw();
  }
  fill(items) {
    grow(this.list, this.kids, items.filter(i => i.dir).map(i => i.name),
      name => new Branch(name, this.path ? this.path + "/" + name : name));
    this.known = true;
    if (!this.kids.size) this.list.hidden = true;
    this.draw();
  }
}

/** Dopasowuje gałęzie do listy z serwera; te, które zostają, zachowują swoje rozwinięcie. */
function grow(list, kids, wanted, make) {
  const names = new Set(wanted);
  for (const [k, n] of kids) if (!names.has(k)) { n.item.remove(); kids.delete(k); }
  let added = false;
  for (const name of wanted) if (!kids.has(name)) { kids.set(name, make(name)); added = true; }
  if (added) list.append(...[...kids.values()].sort((a, b) => a.name.localeCompare(b.name, "pl", { numeric: true })).map(n => n.item));
}

const tops = new Map();
const plant = o => grow($("tree"), tops, o.folders.map(f => f.name), name => new Branch(name, name));
function uproot() {
  tops.clear();
  $("tree").replaceChildren();
  $("side").hidden = true;
}

/** Rozwija drzewo do oglądanego folderu i zaznacza go. */
async function reveal(path, mine) {
  const parts = path.split("/");
  let n = tops.get(parts.shift());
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

let me = null;

function gate(title, ...form) {
  dialog.close();
  $("top").hidden = true;
  uproot();
  main.replaceChildren(el("div", { class: "gate" }, $("big").content.cloneNode(true),
    el("div", { class: "card login" }, el("p", { class: "word" }, "broccolino"), el("h1", {}, title), ...form)));
  main.querySelector(".login input")?.focus();
}

const input = (label, props) => { const i = el("input", props); return [el("label", {}, label, i), i]; };
const newPassword = label => input(label + " (co najmniej 10 znaków)", { type: "password", autocomplete: "new-password", minlength: 10, maxlength: 200, required: true });

/** Formularz, którego błędy pokazują się nad przyciskiem. */
function form(label, send, ...kids) {
  const err = el("p", { class: "error", role: "alert" });
  const b = el("button", { type: "submit" }, label);
  return el("form", {
    onsubmit: async e => {
      e.preventDefault();
      b.disabled = true;
      err.textContent = "";
      try { await send(); } catch (x) { err.textContent = x.message; } finally { b.disabled = false; }
    },
  }, ...kids, err, b);
}
const link = (label, run) => el("button", { type: "button", class: "quiet", onclick: run }, label);

async function signIn() {
  let st;
  try { st = await api("state"); } catch (e) { return void main.replaceChildren(empty("bad", el("p", {}, e.message), action("Spróbuj ponownie", "", start))); }
  if (st.user) return start();
  if (st.setup) return setupGate(st);
  const [mailRow, mail] = input("E-mail", { type: "email", autocomplete: "username", required: true });
  const [passRow, pass] = input("Hasło", { type: "password", autocomplete: "current-password", required: true });
  gate("Zaloguj się",
    form("Zaloguj", async () => { await api("login", null, { email: mail.value, password: pass.value }); await start(); }, mailRow, passRow),
    link("Nie pamiętam hasła", () => forgotGate(st, mail.value)));
}

/** Pierwsze konto administratora albo odzyskanie go kluczem serwera. */
function setupGate(st) {
  const [keyRow, key] = input(st.setup && st.old_password ? "Dotychczasowe hasło panelu albo klucz dostępu" : "Klucz dostępu z pliku key.txt", { type: "password", autocomplete: "off", spellcheck: "false", required: true });
  const [mailRow, mail] = input("Twój e-mail", { type: "email", autocomplete: "username", required: true });
  const [nameRow, name] = input("Imię", { autocomplete: "given-name", maxlength: 80 });
  const [passRow, pass] = newPassword("Nowe hasło");
  gate(st.setup ? "Załóż konto administratora" : "Odzyskaj konto właściciela",
    el("p", { class: "soft" }, st.setup
      ? "Pliki, które są już na serwerze, i podłączone urządzenia będą należeć do tego konta."
      : "Kluczem serwera można ustawić nowe hasło konta, które założono jako pierwsze."),
    form("Ustaw hasło", async () => {
      await api("setup", null, { key: key.value.trim(), email: mail.value, name: name.value, password: pass.value });
      await start();
    }, keyRow, st.setup && mailRow, st.setup && nameRow, passRow),
    !st.setup && link("Wróć do logowania", signIn));
}

function forgotGate(st, known) {
  const [mailRow, mail] = input("E-mail", { type: "email", autocomplete: "username", required: true, value: known });
  gate("Nowe hasło",
    st.mail
      ? form("Wyślij link", async () => {
        await api("forgot", null, { email: mail.value });
        gate("Sprawdź pocztę", el("p", {}, "Jeśli konto " + mail.value + " istnieje, za chwilę dostaniesz link do ustawienia nowego hasła. Działa przez godzinę."), link("Wróć do logowania", signIn));
      }, mailRow)
      : el("p", {}, "Ten serwer nie wysyła e-maili. Poproś administratora o link do ustawienia nowego hasła."),
    link("Wróć do logowania", signIn),
    link("Mam klucz serwera", () => setupGate(st)));
}

/** Strona z jednorazowego linku. */
async function codeGate(code) {
  let who;
  try { who = await api("code", null, { code }); } catch (e) {
    return gate("Link nie działa", el("p", {}, e.message), link("Przejdź do logowania", () => { location.hash = "#/"; start(); }));
  }
  const [passRow, pass] = newPassword("Hasło");
  gate(who.first ? "Cześć, " + who.name + "!" : "Ustaw nowe hasło",
    el("p", { class: "soft" }, "Konto: " + who.email),
    form("Ustaw hasło", async () => {
      await api("use_code", null, { code, password: pass.value });
      history.replaceState(null, "", "#/"); // zużyty kod nie ma zostać w pasku adresu
      await start();
    }, el("input", { type: "email", autocomplete: "username", value: who.email, hidden: true }), passRow));
}

$("logout").addEventListener("click", async () => { try { await api("logout", null, {}); } catch (e) { failed(e); } me = null; signIn(); });

// ---- widoki ----

const at = (tab, path = "") => path || tab !== "pliki" ? "#/" + tab + (path ? "/" + path.split("/").map(encodeURIComponent).join("/") : "") : "#/";
const tabs = [["pliki", "Pliki"], ["zmiany", "Ostatnie zmiany"], ["kosz", "Kosz"]];

async function page(tab, path) {
  const [o, shares] = await Promise.all([api("overview"), api("shares")]);
  o.shares = shares;
  plant(o);
  const name = path ? base(path) : "Pliki";
  document.title = path ? name + " – Broccolino" : "Broccolino";
  const parts = path ? path.split("/") : [];
  const crumbs = path && el("p", { class: "crumbs small" }, el("a", { href: "#/" }, "Pliki"),
    parts.flatMap((p, i) => [" / ", i === parts.length - 1 ? p : el("a", { href: at("pliki", parts.slice(0, i + 1).join("/")) }, p)]));
  const n = o.devices.length;
  const head = path ? el("h1", {}, name) : el("div", { class: "hello" }, face(o.folders.length && !n ? "sleep" : "ok"), el("div", {},
    el("h1", {}, name),
    el("p", {}, n ? "Połączone urządzenia: " + o.devices.join(", ") + "." : "Żadne urządzenie nie jest teraz połączone."),
    usage(o.used, o.limit)));
  const view = { pliki: path ? filesView : homeView, zmiany: recentView, kosz: trashView }[tab] || filesView;
  return [
    crumbs, head, path && shareLine(path, shares),
    el("nav", { class: "tabs", "aria-label": "Widok folderu" }, tabs.map(([t, n]) => el("a", { href: at(t, path), "aria-current": t === tab && "page" }, n))),
    ...await view(path, o),
  ];
}

const rights = w => w ? "może zmieniać" : "tylko odczyt";
const inShare = (path, s) => path === s.path || path.startsWith(s.path + "/");

/** Co można zrobić z całym folderem. */
function folderActions(path, o) {
  const theirs = o.shares.find(s => !s.mine && (inShare(path, s) || inShare(s.path, { path })));
  const own = theirs && theirs.path === path;
  return el("div", { class: "end folder-actions" },
    !theirs && action("Udostępnij…", "quiet", () => shareDialog(path)),
    own && action("Zrezygnuj z folderu…", "quiet", () => leaveDialog(theirs)),
    !own && !(theirs && !theirs.write) && action("Usuń folder…", "quiet", () => removeFolder(path, o.keep.deleted, o.shares)));
}

/** Kto jeszcze widzi ten folder. */
function shareLine(path, shares) {
  const s = shares.find(s => inShare(path, s));
  if (!s) return null;
  return el("p", { class: "soft small" }, s.mine
    ? "Udostępniasz: " + s.guests.map(g => g.name + " (" + rights(g.write) + ")").join(", ") + "."
    : "Udostępnia: " + s.from.name + " · " + rights(s.write) + ". Nie zajmuje Twojego miejsca.");
}

/** Pole wyszukujące osobę po kilku literach imienia albo po całym adresie. */
function personField() {
  const [row, text] = input("Imię albo cały e-mail osoby", { type: "search", required: true, autocomplete: "off", spellcheck: "false" });
  const list = el("div", { class: "found", role: "group", "aria-label": "Pasujące osoby", "aria-live": "polite" });
  let chosen = null, found = [], timer, asked = 0;
  const choose = p => { chosen = p; text.value = p.name; list.replaceChildren(el("p", { class: "soft small" }, "Wybrano: " + p.name + " · " + p.email)); };
  const search = async () => {
    const mine = ++asked, q = text.value.trim();
    const r = q.length < 2 ? [] : await api("people", { q });
    if (mine !== asked) return; // w tym czasie wpisano coś innego
    found = r;
    list.replaceChildren(...(r.length ? r.map(p => el("button", { type: "button", class: "quiet", onclick: () => choose(p) }, p.name, el("span", { class: "soft small" }, p.email)))
      : q.length < 2 ? [] : [el("p", { class: "soft small" }, "Nikt nie pasuje.")]));
  };
  text.addEventListener("input", () => { chosen = null; found = []; asked++; clearTimeout(timer); timer = setTimeout(() => search().catch(failed), 200); });
  const get = async () => {
    if (!chosen) { clearTimeout(timer); await search(); if (found.length === 1) choose(found[0]); }
    if (!chosen) throw new Error(found.length ? "Wybierz osobę z listy." : "Nie ma takiej osoby na tym serwerze.");
    return chosen;
  };
  return [el("div", {}, row, list), get];
}

/** Komu udostępniony jest folder; pozwala dodawać osoby i zmieniać ich prawa. */
async function shareDialog(path) {
  const s = (await api("shares")).find(s => s.mine && s.path === path);
  const [personRow, person] = personField();
  const [writeRow, write] = select("Co może robić", [["yes", "Oglądać i zmieniać"], ["no", "Tylko oglądać"]], "yes");
  const give = (user, w) => api("share", null, { path, user, write: w });
  const again = async () => { await render(); await shareDialog(path); };
  openDialog("Udostępnij „" + base(path) + "”",
    s && el("ul", { class: "rows" }, s.guests.map(g => el("li", {},
      el("span", { class: "name" }, g.name, el("span", { class: "sub soft small" }, g.email + " · " + rights(g.write))),
      action(g.write ? "Tylko odczyt" : "Pozwól zmieniać", "quiet", async () => { await give(g.id, !g.write); await again(); }),
      action("Odbierz", "quiet", async () => { await api("unshare", null, { id: s.id, user: g.id }); toast(g.name + " nie ma już dostępu do tego folderu."); await again(); })))),
    form("Udostępnij", async () => {
      const r = await give((await person()).id, write.value === "yes");
      toast("Folder pojawi się u: " + r.name + ".");
      await again();
    }, personRow, writeRow),
    el("p", { class: "soft small" }, "Folder pojawi się u tej osoby obok jej własnych, także na komputerze. Miejsce zajmuje tylko u Ciebie. Po odebraniu dostępu zniknie u niej."),
    el("div", { class: "foot" }, closeButton()));
}

function leaveDialog(s) {
  openDialog("Zrezygnować z folderu „" + base(s.path) + "”?",
    el("p", {}, "Zniknie z Twoich plików i urządzeń. " + s.from.name + " i pozostałe osoby nadal będą go mieć."),
    el("div", { class: "foot" }, closeButton("Anuluj"), action("Zrezygnuj", "danger", async () => {
      await api("unshare", null, { id: s.id });
      dialog.close();
      toast("Folder zniknie z Twoich urządzeń.");
      location.hash = at("pliki", parent(s.path));
      await render();
    })));
}

/** Zajęte miejsce: pasek pokazujemy tylko przy limicie. */
const usage = (used, limit) => el("div", { class: "usage" },
  el("p", { class: "soft small" }, "Zajęte miejsce: " + size(used) + (limit === null ? "" : " z " + size(limit)) + ", razem z koszem."),
  limit !== null && el("progress", { max: Math.max(limit, 1), value: used, class: used > limit * 0.9 && "full", "aria-label": "Zajęte miejsce" }));

const sharedMark = (path, shares) => {
  const s = shares.find(s => s.path === path);
  return s && el("span", { class: "sub soft small shared" }, s.mine ? "udostępniony: " + s.guests.map(g => g.name).join(", ") : "od: " + s.from.name);
};

/** Foldery główne z podsumowaniem, a pod nimi pliki leżące luzem. */
async function homeView(_, o) {
  const loose = (await api("list")).filter(f => !f.dir).sort(order);
  return [
    o.folders.length > 0 && el("div", { class: "card" }, el("table", {},
      el("thead", {}, el("tr", {}, el("th", {}, "folder"), el("th", { class: "wide" }, "pliki"), el("th", {}, "rozmiar"),
        el("th", { class: "wide" }, "połączone"), el("th", {}, "zmiana"))),
      el("tbody", {}, o.folders.sort((a, b) => a.name.localeCompare(b.name, "pl", { numeric: true })).map(l => el("tr", {},
        el("td", {}, el("a", { href: at("pliki", l.name) }, l.name), sharedMark(l.name, o.shares),
          l.devices.length > 0 && el("span", { class: "sub soft small" }, "połączone: " + l.devices.join(", "))),
        el("td", { class: "num wide" }, l.files.toLocaleString("pl")),
        el("td", { class: "num" }, size(l.bytes)),
        el("td", { class: "wide" + (l.devices.length ? "" : " soft") }, l.devices.join(", ") || "brak"),
        el("td", {}, l.last ? ago(l.last.time) : "brak", l.last && el("div", { class: "soft small" }, l.last.device)),
      ))))),
    loose.length > 0 && el("section", {}, long(loose, f => fileRow("", f))),
    !o.folders.length && !loose.length && el("div", { class: "card empty" }, "Nie ma jeszcze żadnych plików. Pojawią się, gdy zainstalujesz Broccolino na komputerze i zalogujesz się w nim swoim e-mailem."),
  ];
}

const order = (a, b) => b.dir - a.dir || a.name.localeCompare(b.name, "pl", { numeric: true });

const fileRow = (dir, f) => {
  const path = dir ? dir + "/" + f.name : f.name;
  return el("li", {},
    el("span", { class: "name" },
      f.dir ? el("a", { class: "link dir", href: at("pliki", path) }, f.name + "/")
        : el("button", { class: "link", type: "button", onclick: () => details(path).catch(failed) }, f.name)),
    el("span", { class: "soft small num" }, f.dir ? "" : size(f.size)),
    el("span", { class: "soft small num wide" }, f.dir ? "" : date(f.time)));
};

async function filesView(path, o) {
  let items;
  try { items = await api("list", { path }); }
  catch (e) {
    if (e.code !== 404) throw e;
    return [empty("warn", "Tego folderu już nie ma. ", el("a", { href: "#/" }, "Pokaż wszystkie pliki"))];
  }
  items.sort(order);
  return [
    items.length ? long(items, f => fileRow(path, f)) : empty("ok", "Ten folder jest pusty."),
    folderActions(path, o),
  ];
}

function removeFolder(path, keep, shares) {
  const shared = shares.some(s => inShare(path, s) || inShare(s.path, { path }));
  openDialog("Usunąć folder „" + base(path) + "”?",
    el("p", {}, "Zniknie z serwera i z urządzeń, które synchronizują go jako część większego folderu. Pliki będą w koszu przez " + plural(Math.round(keep / 86400), "dzień", "dni", "dni") + "."),
    shared && el("p", {}, "Zniknie też u osób, którym jest udostępniony."),
    el("p", {}, "Urządzenia połączone dokładnie z tym folderem albo z jego częścią zachowają swoje pliki, ale przestaną je synchronizować."),
    el("div", { class: "foot" }, closeButton("Anuluj"), action("Usuń folder", "danger", async () => {
      await api("delete", null, { path });
      dialog.close();
      toast("Przeniesiono do kosza folder " + base(path) + ".");
      location.hash = at("pliki", parent(path));
    })));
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

async function details(path) {
  const v = await api("versions", { path });
  openDialog(base(path),
    el("p", { class: "soft small" }, "Poprzednie wersje są przechowywane " + plural(Math.round(v.keep / 86400), "dzień", "dni", "dni") + "."),
    el("ul", { class: "rows" }, v.items.map(x => el("li", {},
      el("span", { class: "name" }, date(x.time), x.until === null && el("strong", {}, " – obecna"),
        el("span", { class: "sub soft small" }, size(x.size) + ", " + x.device + (x.path === path ? "" : ", wtedy: " + x.path))),
      el("span", { class: "actions" },
        el("a", { class: "button quiet", href: download(path, x.until === null ? undefined : x.rev), download: true }, "Pobierz"),
        x.until !== null && action("Przywróć", "quiet", async () => {
          await api("restore", null, { path, rev: x.rev });
          dialog.close();
          toast("Przywrócono wersję z " + date(x.time) + ". Trafi na wszystkie urządzenia.");
          await render();
        })),
    ))),
    el("div", { class: "foot" }, closeButton()));
}

async function recentView(dir) {
  const items = await api("recent", { path: dir });
  if (!items.length) return [empty("sleep", "Nie było jeszcze żadnych zmian.")];
  return [long(items, r => el("li", {},
    el("span", { class: "name" }, r.path,
      el("span", { class: "sub soft small" }, (r.size === null ? "usunięto" : r.from ? "przeniesiono z: " + r.from : "zapisano, " + size(r.size)) + " · " + r.device)),
    el("span", { class: "soft small num" }, ago(r.time)),
  ))];
}

async function trashView(dir) {
  const t = await api("trash", { path: dir });
  if (!t.items.length) return [empty("ok", "Kosz jest pusty.")];
  const total = t.items.reduce((a, v) => a + v.size, 0);
  const restore = async path => {
    const r = await api("restore", null, { path });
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
      action("Opróżnij kosz", "quiet", () => openDialog(dir ? "Usunąć na zawsze to, co było w folderze „" + base(dir) + "”?" : "Opróżnić cały kosz?",
        el("p", {}, "Z serwera znikną na zawsze: " + files(t.items.length) + " (" + size(total) + "). Tego nie da się cofnąć."),
        el("div", { class: "foot" }, closeButton("Anuluj"), action("Usuń na zawsze", "danger", async () => {
          const r = await api("empty_trash", null, { path: dir });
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

// ---- konto ----

async function accountPage() {
  const a = await api("me");
  const [oldRow, old] = input("Obecne hasło", { type: "password", autocomplete: "current-password", required: true });
  const [passRow, pass] = newPassword("Nowe hasło");
  return [
    el("h1", {}, me.name), el("p", { class: "soft" }, me.email + (me.admin ? " · administrator" : "")),
    usage(a.used, a.limit),
    el("section", {}, el("h2", {}, "Moje urządzenia"),
      a.devices.length ? el("ul", { class: "card rows" }, a.devices.map(d => el("li", {},
        el("span", { class: "name" }, d.name, el("span", { class: "sub soft small" }, (d.online ? "połączone teraz" : "ostatnio: " + ago(d.seen)) + " · dodane " + date(d.created))),
        action("Odłącz", "quiet", () => openDialog("Odłączyć „" + d.name + "”?",
          el("p", {}, "To urządzenie straci dostęp do konta. Pliki, które ma już na dysku, na nim zostaną. Aby połączyć je ponownie, trzeba będzie podać hasło."),
          el("div", { class: "foot" }, closeButton("Anuluj"), action("Odłącz urządzenie", "danger", async () => {
            await api("remove_device", null, { id: d.id });
            dialog.close();
            await render();
          })))),
      ))) : el("p", { class: "soft" }, "Nie ma jeszcze urządzeń zalogowanych na to konto."),
      me.owner && el("p", { class: "soft small" }, "Urządzenia połączone dawniej kluczem serwera działają dalej, ale nie ma ich na tej liście.")),
    el("section", {}, el("h2", {}, "Zmiana hasła"), el("div", { class: "card narrow" }, form("Zmień hasło", async () => {
      await api("password", null, { old: old.value, password: pass.value });
      toast("Hasło zmienione. Połączone komputery działają dalej.");
      await render();
    }, oldRow, passRow))),
  ];
}

// ---- administracja ----

const GB = 1e9;

function select(label, options, value) {
  const s = el("select", {}, options.map(([v, t]) => el("option", { value: v, selected: v === value }, t)));
  return [el("label", {}, label, s), s];
}

/** Link do ustawienia hasła; pokazuje się tylko raz, bo serwer pamięta sam jego skrót. */
function showLink(email, r) {
  const url = location.origin + "/#/haslo/" + r.code;
  const box = el("input", { value: url, readonly: true, onfocus: e => e.target.select(), "aria-label": "Link do ustawienia hasła" });
  openDialog("Link do ustawienia hasła",
    el("p", {}, r.sent === true ? "Wysłano go na adres " + email + ". Możesz też przekazać go samodzielnie:" : "Przekaż ten link osobie z adresem " + email + ":"),
    typeof r.sent === "string" && el("p", { class: "error" }, "E-maila nie udało się wysłać: " + r.sent),
    box, el("p", { class: "soft small" }, "Działa przez 7 dni i tylko raz. Kto go ma, może ustawić hasło tego konta."),
    el("div", { class: "foot" }, closeButton(), action("Kopiuj", "", async () => {
      box.focus();
      box.select();
      // Bez HTTPS przeglądarka nie udostępnia nowszego sposobu kopiowania.
      if (navigator.clipboard) await navigator.clipboard.writeText(url); else document.execCommand("copy");
      toast("Skopiowano link.");
    })));
}

function userDialog(u, mine) {
  const [mailRow, mail] = input("E-mail", { type: "email", required: true, value: u?.email });
  const [nameRow, name] = input("Imię i nazwisko", { maxlength: 80, value: u?.name });
  const [rankRow, rank] = select("Ranga", [["user", "Użytkownik"], ["admin", "Administrator"]], u?.admin ? "admin" : "user");
  const [quotaRow, quota] = input("Miejsce w GB (puste: bez limitu)", { type: "number", min: 0, step: "any", value: u ? u.quota === null ? "" : u.quota / GB : 50 });
  const adjust = () => { quotaRow.hidden = rank.value === "admin"; };
  rank.addEventListener("change", adjust);
  adjust();
  const values = blocked => ({ id: u?.id, email: mail.value, name: name.value, admin: rank.value === "admin", quota: quota.value === "" ? null : Math.round(Number(quota.value) * GB), blocked });
  const save = async v => { await api("admin/edit_user", null, v); dialog.close(); await render(); };
  openDialog(u ? u.name : "Nowy użytkownik",
    form(u ? "Zapisz" : "Utwórz konto", async () => {
      if (u) return save(values(u.blocked));
      const r = await api("admin/add_user", null, values(false));
      await render();
      showLink(mail.value, r);
    }, mailRow, nameRow, !mine && rankRow, quotaRow, !u && el("p", { class: "soft small" }, "Hasło ustawi ta osoba sama, przez jednorazowy link.")),
    el("div", { class: "foot" }, closeButton("Anuluj"),
      u && action("Link do hasła", "quiet", async () => showLink(u.email, await api("admin/link", null, { id: u.id }))),
      u && !mine && action(u.blocked ? "Odblokuj" : "Zablokuj", "quiet", () => save({ ...u, blocked: !u.blocked })),
      u && !mine && action("Usuń…", "danger", () => openDialog("Usunąć konto " + u.email + "?",
        el("p", {}, "Znikną wszystkie pliki tego konta na serwerze, razem z koszem i wersjami (" + size(u.used) + "). Tego nie da się cofnąć. Pliki pobrane na jego urządzenia tam zostaną."),
        el("p", { class: "soft" }, "Jeśli chcesz tylko odebrać dostęp, zablokuj konto."),
        el("div", { class: "foot" }, closeButton("Anuluj"), action("Usuń konto i pliki", "danger", async () => {
          await api("admin/delete_user", null, { id: u.id });
          dialog.close();
          toast("Usunięto konto " + u.email + ".");
          await render();
        })))),
    ));
}

async function mailDialog() {
  const m = await api("admin/mail");
  const [hostRow, host] = input("Serwer poczty (SMTP)", { required: true, value: m?.host, placeholder: "smtp.example.com" });
  const [secRow, sec] = select("Szyfrowanie", [["tls", "TLS (port 465)"], ["starttls", "STARTTLS (port 587)"], ["none", "brak – tylko we własnej sieci"]], m?.security || "tls");
  const [portRow, port] = input("Port", { type: "number", min: 1, max: 65535, required: true, value: m?.port || 465 });
  sec.addEventListener("change", () => { port.value = { tls: 465, starttls: 587, none: 25 }[sec.value]; });
  const [userRow, user] = input("Login", { autocomplete: "off", value: m?.user });
  const [passRow, pass] = input(m?.has_password ? "Hasło (puste: bez zmiany)" : "Hasło", { type: "password", autocomplete: "new-password" });
  const [fromRow, from] = input("Nadawca", { required: true, value: m?.from, placeholder: "broccolino@example.com" });
  const [addrRow, addr] = input("Adres panelu w linkach", { type: "url", required: true, value: m?.address || location.origin });
  openDialog("Wysyłanie e-maili",
    el("p", { class: "soft" }, "Potrzebne do samodzielnego odzyskiwania hasła i zaproszeń. Przed zapisaniem serwer wyśle próbną wiadomość na " + me.email + "."),
    form("Wyślij próbę i zapisz", async () => {
      await api("admin/mail", null, { host: host.value, port: Number(port.value), security: sec.value, user: user.value, password: pass.value, from: from.value, address: addr.value });
      dialog.close();
      toast("Poczta działa. Wiadomość próbna jest na " + me.email + ".");
      await render();
    }, hostRow, secRow, portRow, userRow, passRow, fromRow, addrRow),
    el("div", { class: "foot" }, closeButton("Anuluj"), m && action("Wyłącz pocztę", "quiet", async () => {
      await api("admin/mail", null, { off: true });
      dialog.close();
      await render();
    })));
}

async function adminPage() {
  if (!me.admin) return [empty("warn", "Ta strona jest tylko dla administratorów.")];
  const [a, m] = await Promise.all([api("admin/users"), api("admin/mail")]);
  const rank = u => u.owner ? "właściciel serwera" : u.admin ? "administrator" : "użytkownik";
  return [
    el("div", { class: "bar" }, el("h1", {}, "Użytkownicy"), action("Dodaj użytkownika", "", () => userDialog())),
    el("ul", { class: "card rows" }, a.users.map(u => el("li", { class: u.blocked && "soft" },
      el("span", { class: "name" },
        el("button", { class: "link", type: "button", disabled: u.owner && u.id !== a.me, onclick: () => userDialog(u, u.id === a.me) }, u.name),
        el("span", { class: "sub soft small" }, u.email + " · " + rank(u)
          + (u.blocked ? " · zablokowane" : u.active ? u.seen ? " · aktywność: " + ago(u.seen) : "" : " · czeka na ustawienie hasła"))),
      el("span", { class: "quota soft small num" }, size(u.used) + (u.admin || u.quota === null ? "" : " / " + size(u.quota)),
        !u.admin && u.quota !== null && el("progress", { max: Math.max(u.quota, 1), value: u.used, class: u.used > u.quota * 0.9 && "full", "aria-label": "Zajęte miejsce" })),
      (!u.owner || u.id === a.me) && action("Zmień", "quiet", () => userDialog(u, u.id === a.me)),
    ))),
    el("p", { class: "soft small end" }, "Dane wszystkich kont na dysku serwera: " + size(a.disk) + ", razem z koszami i poprzednimi wersjami. Administrator nie widzi cudzych plików."),
    el("section", {}, el("h2", {}, "Poczta"), el("div", { class: "bar" },
      el("p", {}, m ? "Serwer wysyła e-maile przez " + m.host + "." : "Wyłączona. Bez niej użytkownik, który zapomni hasła, musi poprosić Cię o link."),
      action(m ? "Zmień" : "Skonfiguruj", "quiet", mailDialog))),
  ];
}

// ---- nawigacja ----

let turn = 0;
async function render() {
  const mine = ++turn;
  const [tab, ...rest] = location.hash.replace(/^#\/?/, "").split("/");
  const path = rest.map(decodeURIComponent).join("/");
  let view;
  try {
    const special = { konto: accountPage, admin: adminPage }[tab];
    if (special) {
      plant(await api("overview"));
      view = await special();
      document.title = (tab === "admin" ? "Administracja" : "Konto") + " – Broccolino";
    } else {
      view = await page(tab || "pliki", path);
    }
  } catch (e) {
    if (e.code === 401) return;
    view = [empty("bad", el("p", {}, e.message), action("Spróbuj ponownie", "", render))];
  }
  // Wolniejsza odpowiedź na poprzednie kliknięcie nie może zastąpić nowszego widoku.
  if (mine !== turn) return;
  main.replaceChildren(...view.filter(Boolean));
  // Drzewo jest dodatkiem: gdy się nie wczyta, lista plików i tak działa.
  reveal(path, mine).catch(() => {});
}

async function start() {
  const code = location.hash.match(/^#\/haslo\/([0-9a-f]+)$/);
  if (code) return codeGate(code[1]);
  let st;
  try { st = await api("state"); } catch { return signIn(); }
  if (!st.user) return signIn();
  me = st.user;
  $("top").hidden = $("side").hidden = false;
  $("admin").hidden = !me.admin;
  $("top").querySelector(".brand").title = "Wersja " + st.version;
  await render();
}
window.addEventListener("hashchange", () => { dialog.close(); drawer(false); if (location.hash.startsWith("#/haslo/") || !me) return start(); render(); window.scrollTo(0, 0); });
start();
