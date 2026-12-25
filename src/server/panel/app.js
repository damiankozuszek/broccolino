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
const empty = (...kids) => el("div", { class: "empty" }, ...kids);
/** Jedyny brokuł na stronie jest na górze, więc to on robi miny. */
const feel = mood => $("mark").replaceChildren(face(mood));

const SVG = "http://www.w3.org/2000/svg";
function svg(tag, props, ...kids) {
  const e = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(props)) e.setAttribute(k, v);
  e.append(...kids);
  return e;
}
const icon = name => svg("svg", { class: "icon i-" + name, "aria-hidden": "true" }, svg("use", { href: "#" + name }));

/** Awatar: brokuł z pikseli, którego koronę, kolor i minę wyznacza ziarno konta. */
function avatar(seed) {
  const bytes = (seed || "000000000000000000000000").match(/../g).map(x => parseInt(x, 16));
  const bit = i => bytes[i >> 3] >> (i & 7) & 1;
  const px = (x, y, c) => svg("rect", { x, y, width: 1.02, height: 1.02, class: c });
  const out = [];
  let n = 0;
  // Lewa połowa korony losowo, prawa jest jej odbiciem.
  [[3, 4], [2, 4], [1, 4], [1, 4], [1, 4], [2, 4]].forEach(([from, to], y) => {
    for (let x = from; x <= to; x++) {
      const shade = bit(n++) + 2 * bit(n++), edge = x === from && y !== 5;
      if (edge && shade === 0) continue;
      const c = ["b", "a", "b", "c"][shade];
      out.push(px(x, y + 1, c), px(9 - x, y + 1, c));
    }
  });
  for (let y = 7; y <= 9; y++) for (let x = 2; x <= 7; x++) out.push(px(x, y, "s"));
  const eyes = bytes[10] % 3;
  out.push(px(3, 8, "e"), px(6, 8, "e"));
  if (eyes === 1) out.push(px(3, 7, "e"), px(6, 7, "e"));
  if (eyes === 2) out.push(px(4, 9, "e"), px(5, 9, "e"));
  return svg("svg", { class: "avatar p" + bytes[11] % 6, viewBox: "0 0 10 11", "aria-hidden": "true" }, ...out);
}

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
const day = t => new Date(t * 1000).toLocaleDateString("pl", { dateStyle: "medium" });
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
function flipTheme() {
  root.dataset.theme = root.dataset.theme === "light" ? "dark" : "light";
  try { localStorage.setItem("theme", root.dataset.theme); } catch { /* wybór zadziała do odświeżenia strony */ }
}

// ---- menu ----

const popup = $("menu");
let shown = { button: null, closed: 0 };
popup.addEventListener("beforetoggle", e => {
  if (e.newState !== "closed") return;
  shown.button?.setAttribute("aria-expanded", "false");
  shown.closed = Date.now();
});
popup.addEventListener("keydown", e => {
  const items = [...popup.querySelectorAll("[role=menuitem]")], i = items.indexOf(document.activeElement);
  const next = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: items.length - 1 }[e.key];
  if (next === undefined) return;
  e.preventDefault();
  items.at(next % items.length).focus();
});

/** Pozycja menu: link albo czynność. */
const item = (label, run, cls = "") => typeof run === "string"
  ? el("a", { role: "menuitem", class: cls, href: run, download: run.startsWith("/api/") && "", onclick: () => popup.hidePopover() }, label)
  : el("button", { role: "menuitem", class: cls, type: "button", onclick: () => { popup.hidePopover(); Promise.resolve(run()).catch(failed); } }, label);

function openMenu(button, ...kids) {
  // Naciśnięcie przycisku otwartego menu już je zamknęło; nie otwieramy go od razu na nowo.
  if (shown.button === button && Date.now() - shown.closed < 250) return;
  popup.replaceChildren(...kids.flat().filter(Boolean));
  popup.showPopover();
  shown = { button, closed: 0 };
  button.setAttribute("aria-expanded", "true");
  const b = button.getBoundingClientRect(), m = popup.getBoundingClientRect(), gap = 8;
  popup.style.left = Math.max(gap, Math.min(b.right - m.width, innerWidth - m.width - gap)) + "px";
  popup.style.top = (b.bottom + m.height + gap <= innerHeight ? b.bottom + 4 : Math.max(gap, b.top - m.height - 4)) + "px";
  popup.querySelector("[role=menuitem]")?.focus({ preventScroll: true });
}
const dots = (name, kids) => el("button", { class: "dots", type: "button", "aria-haspopup": "menu", "aria-expanded": "false", "aria-label": "Opcje: " + name,
  onclick: e => openMenu(e.currentTarget, kids()) }, icon("dots"));

$("me").addEventListener("click", e => openMenu(e.currentTarget,
  el("div", { class: "who" }, avatar(me.avatar), el("div", { class: "name" }, el("strong", {}, me.name), el("span", { class: "sub soft small" }, me.email))),
  info && usage(info.used, info.limit),
  el("hr"),
  item("Ostatnie zmiany", "#/zmiany"),
  item("Kosz", "#/kosz"),
  el("hr"),
  item("Konto i urządzenia", "#/konto"),
  me.admin && item("Administracja", "#/admin"),
  item(root.dataset.theme === "light" ? "Ciemny motyw" : "Jasny motyw", flipTheme),
  el("hr"),
  item("Wyloguj", async () => { await api("logout", null, {}); me = null; await signIn(); })));

// ---- logowanie ----

let me = null, info = null;

function gate(title, ...form) {
  dialog.close();
  $("top").hidden = true;
  opened.clear();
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
  try { st = await api("state"); } catch (e) { return void main.replaceChildren(empty(el("p", {}, e.message), action("Spróbuj ponownie", "", start))); }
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

// ---- widoki ----

const at = (tab, path = "") => path || tab !== "pliki" ? "#/" + tab + (path ? "/" + path.split("/").map(encodeURIComponent).join("/") : "") : "#/";
const go = async hash => { if (location.hash === hash || (hash === "#/" && !location.hash)) await render(); else location.hash = hash; };

/** Ścieżka: gdzie jestem i jak wrócić. `end` to nazwa widoku innego niż pliki. */
function pathLine(path, end) {
  const steps = [["Pliki", "#/"], ...(path ? path.split("/") : []).map((p, i, all) => [p, at("pliki", all.slice(0, i + 1).join("/"))])];
  if (end) steps.push([end]);
  const [last] = steps.pop();
  return el("div", { class: "path" },
    el("nav", { "aria-label": "Ścieżka" }, steps.flatMap(([n, to]) => [el("a", { href: to }, n), el("span", { class: "soft", "aria-hidden": "true" }, "/")]), el("h1", {}, last)),
    path && !end && dots(last, () => folderMenu(path)));
}

async function page(tab, path) {
  const [o, shares] = await Promise.all([api("overview"), api("shares")]);
  info = { ...o, shares };
  const [view, end] = { zmiany: [recentView, "Ostatnie zmiany"], kosz: [trashView, "Kosz"] }[tab] || [treeView];
  const name = end || base(path);
  document.title = name ? name + " – Broccolino" : "Broccolino";
  const full = !end && o.limit !== null && o.used > o.limit * 0.95;
  return [
    pathLine(path, end), !end && path && shareLine(path, shares),
    full && el("p", { class: "error" }, "Kończy się miejsce: zajęte " + size(o.used) + " z " + size(o.limit) + ". Gdy go zabraknie, nowe pliki zostaną tylko na komputerze."),
    ...await view(path),
  ];
}

const rights = w => w ? "może zmieniać" : "tylko odczyt";
const inShare = (path, s) => path === s.path || path.startsWith(s.path + "/");

const menuNote = text => text && el("p", { class: "soft small" }, text);

function folderMenu(path) {
  const theirs = info.shares.find(s => !s.mine && (inShare(path, s) || inShare(s.path, { path })));
  const own = theirs && theirs.path === path;
  const top = info.folders.find(f => f.name === path);
  return [
    menuNote(top && files(top.files) + ", " + size(top.bytes)),
    menuNote(shareText(path, info.shares)),
    !theirs && item("Udostępnij…", () => shareDialog(path)),
    item("Ostatnie zmiany", at("zmiany", path)),
    item("Usunięte pliki", at("kosz", path)),
    own && item("Zrezygnuj z folderu…", () => leaveDialog(theirs), "red"),
    !own && !(theirs && !theirs.write) && item("Usuń folder…", () => removeFolder(path, info.keep.deleted, info.shares), "red"),
  ];
}

function fileMenu(path) {
  const s = info.shares.find(s => inShare(path, s));
  return [
    item("Pobierz", download(path)),
    item("Poprzednie wersje", () => details(path)),
    !(s && !s.mine && !s.write) && item("Usuń…", () => removeFile(path, s), "red"),
  ];
}

/** Kto jeszcze widzi ten folder. */
function shareText(path, shares) {
  const s = shares.find(s => inShare(path, s));
  if (!s) return null;
  return s.mine
    ? "Udostępniasz: " + s.guests.map(g => g.name + " (" + rights(g.write) + ")").join(", ") + "."
    : "Udostępnia: " + s.from.name + " · " + rights(s.write) + ". Nie zajmuje Twojego miejsca.";
}
const shareLine = (path, shares) => shareText(path, shares) && el("p", { class: "soft small" }, shareText(path, shares));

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
    list.replaceChildren(...(r.length ? r.map(p => el("button", { type: "button", class: "quiet", onclick: () => choose(p) }, avatar(p.avatar), el("span", { class: "name" }, p.name), el("span", { class: "soft small" }, p.email)))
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
    s && el("ul", { class: "rows" }, s.guests.map(g => el("li", { class: "person" }, avatar(g.avatar),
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
      await go(at("pliki", parent(s.path)));
    })));
}

/** Zajęte miejsce: pasek pokazujemy tylko przy limicie. */
const usage = (used, limit) => el("div", { class: "usage" },
  el("p", { class: "soft small" }, "Zajęte: " + size(used) + (limit === null ? "" : " z " + size(limit))),
  limit !== null && el("progress", { max: Math.max(limit, 1), value: used, class: used > limit * 0.9 && "full", "aria-label": "Zajęte miejsce" }));

const order = (a, b) => b.dir - a.dir || a.name.localeCompare(b.name, "pl", { numeric: true });

/** Rozwinięte foldery; pamiętamy je, żeby odświeżenie niczego nie zwijało. */
const opened = new Set();

async function treeView(path) {
  let list;
  try { list = await branch(path); }
  catch (e) {
    if (e.code !== 404) throw e;
    return [empty("Tego folderu już nie ma.")];
  }
  if (list) return [list];
  return [empty(path ? "Ten folder jest pusty." : "Nie ma jeszcze żadnych plików. Pojawią się, gdy zainstalujesz Broccolino na komputerze i zalogujesz się w nim swoim e-mailem.")];
}

/** Zawartość folderu razem z tym, co jest w nim rozwinięte. `null`, gdy jest pusty. */
async function branch(path) {
  const items = (await api("list", { path: path || undefined })).sort(order);
  if (!items.length) return null;
  const list = el("ul", { class: "tree" });
  let n = 0;
  // Po 500 pozycji, żeby przeglądarka nie stanęła na folderze z tysiącami plików.
  const more = el("li", { class: "more" }, action("Pokaż więcej", "quiet", () => add()));
  async function add() {
    const next = items.slice(n, n += 500);
    list.append(...await Promise.all(next.map(f => f.dir ? folderNode(path, f) : fileNode(path, f))));
    if (n < items.length) list.append(more); else more.remove();
  }
  await add();
  return list;
}

async function folderNode(dir, f) {
  const path = dir ? dir + "/" + f.name : f.name;
  const shared = info.shares.find(s => s.path === path);
  const arrow = el("button", { class: "arrow", type: "button", "aria-label": "Zawartość: " + f.name, onclick: () => flip(!opened.has(path)).catch(failed) }, icon("arrow"));
  const node = el("li", {}, el("div", { class: "row" }, arrow,
    el("a", { class: "name", href: at("pliki", path) }, icon(shared ? "folder-shared" : "folder"), el("span", {}, f.name, shared && el("span", { class: "hidden" }, " (udostępniony)"))),
    dots(f.name, () => folderMenu(path))));
  async function flip(open) {
    if (open) opened.add(path); else opened.delete(path);
    arrow.setAttribute("aria-expanded", open);
    const inside = open && (await branch(path) || el("p", { class: "soft small none" }, "pusty"));
    if (open !== opened.has(path)) return; // w tym czasie kliknięto jeszcze raz
    node.querySelector(":scope > ul, :scope > p")?.remove();
    if (inside) node.append(inside);
  }
  arrow.setAttribute("aria-expanded", "false");
  if (opened.has(path)) await flip(true).catch(() => { opened.delete(path); arrow.setAttribute("aria-expanded", "false"); });
  return node;
}

function fileNode(dir, f) {
  const path = dir ? dir + "/" + f.name : f.name;
  return el("li", {}, el("div", { class: "row" }, el("span", { class: "arrow" }),
    el("button", { class: "name", type: "button", onclick: () => details(path).catch(failed) }, icon("file"), el("span", {}, f.name)),
    el("span", { class: "soft small num" }, size(f.size)),
    el("span", { class: "soft small num wide" }, day(f.time)),
    dots(f.name, () => fileMenu(path))));
}

function removeFile(path, shared) {
  openDialog("Usunąć „" + base(path) + "”?",
    el("p", {}, "Zniknie z serwera i ze wszystkich urządzeń" + (shared ? ", także u osób, którym jest udostępniony" : "") + ". W koszu będzie przez " + plural(Math.round(info.keep.deleted / 86400), "dzień", "dni", "dni") + "."),
    el("div", { class: "foot" }, closeButton("Anuluj"), action("Usuń", "danger", async () => {
      await api("delete", null, { path });
      dialog.close();
      toast("Przeniesiono do kosza: " + base(path) + ".");
      await render();
    })));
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
      // Usunięto oglądany folder albo jeden z tych, które widać w drzewie.
      const here = decodeURIComponent(location.hash.replace(/^#\/(pliki\/?)?/, ""));
      if (inShare(here, { path })) await go(at("pliki", parent(path))); else await render();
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
  if (!items.length) return [empty("Nie było jeszcze żadnych zmian.")];
  return [long(items, r => el("li", {},
    el("span", { class: "name" }, r.path,
      el("span", { class: "sub soft small" }, (r.size === null ? "usunięto" : r.from ? "przeniesiono z: " + r.from : "zapisano, " + size(r.size)) + " · " + r.device)),
    el("span", { class: "soft small num" }, ago(r.time)),
  ))];
}

async function trashView(dir) {
  const t = await api("trash", { path: dir });
  if (!t.items.length) return [empty("Kosz jest pusty.")];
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
    pathLine("", "Konto"),
    el("div", { class: "who" }, avatar(me.avatar), el("div", { class: "name" }, el("strong", {}, me.name), el("span", { class: "sub soft small" }, me.email + (me.admin ? " · administrator" : "")))),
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
  if (!me.admin) return [empty("Ta strona jest tylko dla administratorów.")];
  const [a, m] = await Promise.all([api("admin/users"), api("admin/mail")]);
  const rank = u => u.owner ? "właściciel serwera" : u.admin ? "administrator" : "użytkownik";
  return [
    pathLine("", "Administracja"),
    el("div", { class: "bar" }, el("h2", {}, "Użytkownicy"), action("Dodaj użytkownika", "", () => userDialog())),
    el("ul", { class: "card rows" }, a.users.map(u => el("li", { class: "person" + (u.blocked ? " soft" : "") }, avatar(u.avatar),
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
  let mood = "ok";
  try {
    const special = { konto: accountPage, admin: adminPage }[tab];
    if (special) {
      view = await special();
      document.title = (tab === "admin" ? "Administracja" : "Konto") + " – Broccolino";
    } else {
      view = await page(tab || "pliki", path);
    }
  } catch (e) {
    if (e.code === 401) return;
    mood = "bad";
    view = [empty(el("p", {}, e.message), action("Spróbuj ponownie", "", render))];
  }
  // Wolniejsza odpowiedź na poprzednie kliknięcie nie może zastąpić nowszego widoku.
  if (mine !== turn) return;
  feel(mood);
  main.replaceChildren(...view.filter(Boolean));
}

async function start() {
  const code = location.hash.match(/^#\/haslo\/([0-9a-f]+)$/);
  if (code) return codeGate(code[1]);
  let st;
  try { st = await api("state"); } catch { return signIn(); }
  if (!st.user) return signIn();
  me = st.user;
  $("top").hidden = false;
  $("me").replaceChildren(avatar(me.avatar));
  $("me").title = me.name;
  $("top").querySelector(".brand").title = "Wersja " + st.version;
  await render();
}
window.addEventListener("hashchange", () => { dialog.close(); popup.hidePopover(); if (location.hash.startsWith("#/haslo/") || !me) return start(); render(); window.scrollTo(0, 0); });
start();
