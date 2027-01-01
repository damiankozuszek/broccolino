"use strict";
const $ = id => document.getElementById(id);
const main = $("main"), dialog = $("dialog");

// File names reach the page only as text, never as HTML.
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

const empty = (...kids) => el("div", { class: "empty" }, ...kids);
/** The name of this installation. */
const APP = BRAND.name || "Broccolino";
/** The logo of this installation, if it has one; the theme decides which of the two is shown. */
const logo = () => BRAND.logo && [["logo", BRAND.logo], ["logo_dark", BRAND.logo_dark]].filter(x => x[1]).map(([place, id]) =>
  el("img", { class: "logo" + (BRAND.logo_dark ? place === "logo" ? " in-light" : " in-dark" : ""), src: "/pic/" + id, alt: APP }));
/** The only broccoli on the page is at the top, so it is the one that makes faces. */
const feel = mood => {
  const own = BRAND.icon || BRAND.logo;
  $("mark").replaceChildren(own ? el("img", { class: "own", src: "/pic/" + own, alt: "" }) : broccoli(mood, mood));
};
if (BRAND.name) $("word").textContent = BRAND.name;

const SVG = "http://www.w3.org/2000/svg";
function svg(tag, props, ...kids) {
  const e = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(props)) e.setAttribute(k, v);
  e.append(...kids);
  return e;
}
const icon = name => svg("svg", { class: "icon i-" + name, "aria-hidden": "true" }, svg("use", { href: "#" + name }));

/** A picture a person has chosen, or a little pixel person: the seed gives the hair, its colour and the face. */
function avatar(id) {
  if (/^img-/.test(id)) return el("img", { class: "avatar own", src: "/pic/" + id, alt: "" });
  const bytes = Array.from({ length: 12 }, (_, i) => parseInt((id || "").slice(i * 2, i * 2 + 2), 16) || 0);
  const bit = i => bytes[i >> 3] >> (i & 7) & 1, out = [];
  const px = (x, y, c) => out.push(svg("rect", { x, y, width: 1.02, height: 1.02, class: c }));
  let n = 0;
  // The left half of the hair is random, the right one is its reflection. src/broccoli.rs draws the same.
  [[3, 4], [2, 4], [1, 4], [1, 4], [1, 4], [2, 4]].forEach(([from, to], y) => {
    for (let x = from; x <= to; x++) {
      const shade = bit(n++) + 2 * bit(n++);
      if (x === from && y !== 5 && !shade) continue;
      const c = ["h2", "h1", "h2", "h3"][shade];
      px(x, y + 1, c);
      px(9 - x, y + 1, c);
    }
  });
  for (let y = 7; y <= 9; y++) for (let x = 2; x <= 7; x++) px(x, y, "skin");
  const eyes = bytes[10] % 3;
  px(3, 8, "eye"); px(6, 8, "eye");
  if (eyes === 1) { px(3, 7, "eye"); px(6, 7, "eye"); }
  if (eyes === 2) { px(4, 9, "eye"); px(5, 9, "eye"); }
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
    throw new ApiError(0, T("The server is not responding. Check your connection and try again."));
  }
  const v = await r.json().catch(() => ({}));
  if (r.status === 401) signedOut();
  if (!r.ok) throw new ApiError(r.status, v.error || T("Server error {}", r.status));
  return v;
}
/** The session has expired. A link meant for one person is opened in the panel, after signing in. */
function signedOut() {
  me = null;
  if (scope.page) location.replace("/#/from/" + scope.token); else signIn();
  throw new ApiError(401, "");
}
// Without URLSearchParams: it writes a space as "+".
const query = a => Object.entries(a).filter(x => x[1] !== undefined).map(([k, v]) => k + "=" + encodeURIComponent(v)).join("&");

const files = n => Tn("{} file|{} files", n);
function size(b) {
  if (b < 1000) return b + " B";
  for (const u of ["KB", "MB", "GB", "TB"]) {
    b /= 1000;
    if (b < 999.5 || u === "TB") return b.toLocaleString(LOCALE, { maximumFractionDigits: b < 10 ? 1 : 0 }) + " " + u;
  }
}
const date = t => new Date(t * 1000).toLocaleString(LOCALE, { dateStyle: "medium", timeStyle: "short" });
function ago(t) {
  const s = Date.now() / 1000 - t;
  if (s < 60) return T("just now");
  if (s < 3600) return T("{} min ago", Math.floor(s / 60));
  if (s < 86400) return T("{} h ago", Math.floor(s / 3600));
  return date(t);
}
const day = t => new Date(t * 1000).toLocaleDateString(LOCALE, { dateStyle: "medium" });
const base = p => p.slice(p.lastIndexOf("/") + 1);
const parent = p => p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "";
const daysLeft = (v, keep) => Math.max(0, Math.floor((v.until + keep - Date.now() / 1000) / 86400));
const download = (path, rev) => "/api/download?" + query({ path, rev, link: scope.token });
const inside = (dir, name) => dir ? dir + "/" + name : name;

let toastTimer;
function toast(text) {
  const t = $("toast");
  t.textContent = text;
  // Opened anew it gets above a dialog that may have appeared later.
  if (t.matches(":popover-open")) t.hidePopover();
  t.showPopover();
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.hidePopover(), 6000);
}
const failed = e => { if (e.message) toast(e.message); };

/** A button that cannot be pressed again before the first action ends. */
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
const closeButton = (label = T("Close")) => el("button", { class: "quiet", type: "button", onclick: () => dialog.close() }, label);
dialog.addEventListener("click", e => { if (e.target === dialog) dialog.close(); });

for (const [id, label] of [["me", T("Account")], ["picked", T("Selected")], ["transfers", T("Uploads and downloads")]]) $(id).setAttribute("aria-label", label);

// ---- theme ----

function setTheme(t) {
  try { localStorage.setItem("theme", t); } catch { /* the choice works until the page is reloaded */ }
  showTheme(t);
}
const themes = () => el("div", { class: "themes", role: "group", "aria-label": T("Theme") }, [["light", T("Light")], ["dark", T("Dark")], ["system", T("System")]].map(([t, label]) =>
  el("button", { role: "menuitemradio", type: "button", "aria-checked": String(themeChoice() === t), title: t === "system" ? T("The same as in the browser") : null, onclick: e => {
    setTheme(t);
    for (const b of e.currentTarget.parentNode.children) b.setAttribute("aria-checked", b === e.currentTarget);
  } }, label)));

// ---- menu ----

const popup = $("menu");
let shown = { button: null, closed: 0 };
popup.addEventListener("beforetoggle", e => {
  if (e.newState !== "closed") return;
  shown.button?.setAttribute("aria-expanded", "false");
  shown.closed = Date.now();
});
popup.addEventListener("keydown", e => {
  const items = [...popup.querySelectorAll("[role^=menuitem]")], i = items.indexOf(document.activeElement);
  const next = { ArrowDown: i + 1, ArrowRight: i + 1, ArrowUp: i - 1, ArrowLeft: i - 1, Home: 0, End: items.length - 1 }[e.key];
  if (next === undefined) return;
  e.preventDefault();
  items.at(next % items.length).focus();
});

/** A menu item: a link or an action. */
const item = (label, run, cls = "") => typeof run === "string"
  ? el("a", { role: "menuitem", class: cls, href: run, download: run.startsWith("/api/") && "", onclick: () => popup.hidePopover() }, label)
  : el("button", { role: "menuitem", class: cls, type: "button", onclick: () => { popup.hidePopover(); Promise.resolve(run()).catch(failed); } }, label);

function openMenu(button, kids, point) {
  // Pressing the button of an open menu has already closed it; we do not open it again right away.
  if (!point && shown.button === button && Date.now() - shown.closed < 250) return;
  // A line only between items: not at the edge and not two in a row.
  const line = k => !k || k.tagName === "HR";
  popup.replaceChildren(...kids.filter(Boolean).filter((k, i, all) => !line(k) || (i > 0 && !line(all[i - 1]) && i < all.length - 1)));
  // An open dialog disables the rest of the page, so its menu has to lie inside it.
  (dialog.open ? dialog : document.body).append(popup);
  popup.showPopover();
  shown = { button, closed: 0 };
  button?.setAttribute("aria-expanded", "true");
  const b = point ? new DOMRect(point.x, point.y, popup.offsetWidth, 0) : button.getBoundingClientRect(), m = popup.getBoundingClientRect(), gap = 8;
  popup.style.left = Math.max(gap, Math.min(b.right - m.width, innerWidth - m.width - gap)) + "px";
  popup.style.top = (b.bottom + m.height + gap <= innerHeight ? b.bottom + 4 : Math.max(gap, b.top - m.height - 4)) + "px";
  popup.querySelector("[role=menuitem]")?.focus({ preventScroll: true });
}
const dots = (name, kids) => el("button", { class: "dots", type: "button", "aria-haspopup": "menu", "aria-expanded": "false", "aria-label": T("Options: {}", name),
  onclick: e => openMenu(e.currentTarget, kids()) }, icon("dots"));

$("me").addEventListener("click", e => openMenu(e.currentTarget, [
  el("div", { class: "who" }, avatar(me.avatar), el("div", { class: "name" }, el("strong", {}, me.name), el("span", { class: "sub soft small" }, me.email))),
  info && usage(info.used, info.limit),
  el("hr"),
  item(T("Recent changes"), "#/changes"),
  item(T("Shares"), "#/shares"),
  item(T("Trash"), "#/trash"),
  el("hr"),
  // Coming from the program on a computer gives no access to the account; that requires signing in.
  !me.window && item(T("Account and devices"), "#/account"),
  !me.window && me.admin && item(T("Administration"), "#/admin"),
  themes(),
  langPicker(),
  el("hr"),
  item(me.window ? T("Sign in") : T("Sign out"), async () => { await api("logout", null, {}); me = null; await signIn(); }),
  el("p", { class: "soft small" }, T("Server version: {}", me.version))]));

// ---- signing in ----

let me = null, info = null;
/** Where the files being viewed come from: the `token` of a link or the own tree; `page`: the public page of a link. */
let scope = { token: undefined, page: false, link: null };

function gate(title, ...form) {
  dialog.close();
  $("top").hidden = true;
  opened.clear();
  clearPicked();
  main.replaceChildren(el("div", { class: "gate" }, logo() ? el("div", { class: "logos" }, logo()) : BRAND.icon ? el("div", { class: "logos" }, el("img", { class: "logo", src: "/pic/" + BRAND.icon, alt: "" })) : $("big").content.cloneNode(true),
    el("div", { class: "card login" }, !BRAND.logo && el("p", { class: "word" }, BRAND.name || "broccolino"), el("h1", {}, title), ...form, langPicker())));
  main.querySelector(".login input")?.focus();
}

const input = (label, props) => { const i = el("input", props); return [el("label", {}, label, i), i]; };
const newPassword = label => input(T("{} (at least 10 characters)", label), { type: "password", autocomplete: "new-password", minlength: 10, maxlength: 200, required: true });

/** A form whose errors appear above the button. */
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
  try { st = await api("state"); } catch (e) { return void main.replaceChildren(empty(el("p", {}, e.message), action(T("Try again"), "", start))); }
  if (st.user) return start();
  if (st.setup) return setupGate(st);
  const [mailRow, mail] = input("E-mail", { type: "email", autocomplete: "username", required: true });
  const [passRow, pass] = input(T("Password"), { type: "password", autocomplete: "current-password", required: true });
  gate(T("Sign in"),
    form(T("Sign in"), async () => { await api("login", null, { email: mail.value, password: pass.value }); await start(); }, mailRow, passRow),
    link(T("I forgot my password"), () => forgotGate(st, mail.value)));
}

/** The first administrator account, or recovering it with the server key. */
function setupGate(st) {
  const fresh = st.setup && !st.setup_key;
  const [keyRow, key] = input(st.setup && st.old_password ? T("The current panel password or the access key") : T("The access key from the key.txt file"), { type: "password", autocomplete: "off", spellcheck: "false", required: !fresh });
  const [mailRow, mail] = input(T("Your e-mail"), { type: "email", autocomplete: "username", required: true });
  const [nameRow, name] = input(T("Name"), { autocomplete: "given-name", maxlength: 80 });
  const [passRow, pass] = newPassword(st.setup ? T("Password") : T("New password"));
  gate(st.setup ? T("Create the administrator account") : T("Recover the owner's account"),
    el("p", { class: "soft" }, fresh ? T("This server is new. The first account will manage it.") : st.setup
      ? T("The files already on the server and the connected devices will belong to this account.")
      : T("With the server key you can set a new password for the account created first.")),
    form(st.setup ? T("Create account") : T("Set password"), async () => {
      await api("setup", null, { key: key.value.trim(), email: mail.value, name: name.value, password: pass.value });
      await start();
    }, !fresh && keyRow, st.setup && mailRow, st.setup && nameRow, passRow),
    !st.setup && link(T("Back to signing in"), signIn));
}

function forgotGate(st, known) {
  const [mailRow, mail] = input("E-mail", { type: "email", autocomplete: "username", required: true, value: known });
  gate(T("New password"),
    st.mail
      ? form(T("Send link"), async () => {
        await api("forgot", null, { email: mail.value });
        gate(T("Check your mail"), el("p", {}, T("If the account {} exists, you will get a link for setting a new password in a moment. It works for an hour.", mail.value)), link(T("Back to signing in"), signIn));
      }, mailRow)
      : el("p", {}, T("This server does not send e-mails. Ask the administrator for a link for setting a new password.")),
    link(T("Back to signing in"), signIn),
    link(T("I have the server key"), () => setupGate(st)));
}

/** The page of a one-time link. */
async function codeGate(code) {
  let who;
  try { who = await api("code", null, { code }); } catch (e) {
    return gate(T("The link does not work"), el("p", {}, e.message), link(T("Go to signing in"), () => { location.hash = "#/"; start(); }));
  }
  const [passRow, pass] = newPassword(T("Password"));
  gate(who.first ? T("Hello, {}!", who.name) : T("Set a new password"),
    el("p", { class: "soft" }, T("Account: {}", who.email)),
    form(T("Set password"), async () => {
      await api("use_code", null, { code, password: pass.value });
      history.replaceState(null, "", "#/"); // a used code should not stay in the address bar
      await start();
    }, el("input", { type: "email", autocomplete: "username", value: who.email, hidden: true }), passRow));
}

// ---- views ----

const at = (tab, path = "") => {
  const home = scope.token && !scope.page ? "#/from/" + scope.token : "#";
  return path || tab !== "files" ? home + "/" + tab + (path ? "/" + path.split("/").map(encodeURIComponent).join("/") : "") : home + "/";
};
const go = async hash => { if (location.hash === hash || (hash === "#/" && !location.hash)) await render(); else location.hash = hash; };

/** The path: where I am and how to go back. `end` is the name of a view other than files. */
function pathLine(path, end, ...tools) {
  const steps = [[scope.link ? scope.link.title : T("Files"), { href: at("files"), dir: "" }], ...(path ? path.split("/") : []).map((p, i, all) => [p, { href: at("files", all.slice(0, i + 1).join("/")), dir: all.slice(0, i + 1).join("/") }])];
  if (scope.token && !scope.page) steps.unshift([T("Files"), "#/"]);
  if (end) steps.push([end]);
  const [last] = steps.pop();
  return el("div", { class: "path" },
    el("nav", { "aria-label": T("Path") }, steps.flatMap(([n, to]) => [el("a", { href: to.href ?? to, "data-dir": to.dir, draggable: "false" }, n), el("span", { class: "soft", "aria-hidden": "true" }, "/")]), el("h1", {}, last)),
    ...tools);
}

/** The state of the account and the shares; every view of the own files needs them. */
async function loadInfo() {
  const [o, shares, links] = await Promise.all([api("overview"), api("shares"), api("links")]);
  info = { ...o, shares, links };
}

async function page(tab, path) {
  const [view, end] = { changes: [recentView, T("Recent changes")], trash: [trashView, T("Trash")] }[tab] || [treeView];
  const name = end || base(path) || scope.link?.title;
  document.title = name ? name + " – " + APP : APP;
  const o = info, full = !end && !scope.token && o.limit !== null && o.used > o.limit * 0.95;
  const find = !end && !scope.token && el("a", { class: "dots", href: "#/search", title: T("Search"), "aria-label": T("Search") }, icon("search"));
  const plus = !end && allowed(path) & UPLOAD && el("button", { class: "dots plus", type: "button", title: T("Add"), "aria-label": T("Add"), "aria-haspopup": "menu", "aria-expanded": "false", onclick: e => openMenu(e.currentTarget, newMenu(path)) }, icon("plus"));
  return [
    pathLine(path, end, el("span", { class: "gap" }), find, plus, path && !end && dots(base(path), () => folderMenu({ path, dir: true }))),
    !end && shareLine(path),
    full && el("p", { class: "error" }, T("Space is running out: {} of {} used. Without it, new files will stay only on the computer.", size(o.used), size(o.limit))),
    ...await view(path),
  ];
}

// ---- permissions: the same bits as on the server ----

const VIEW = 1, DOWNLOAD = 2, EDIT = 4, SHARE = 8, UPLOAD = 16, ALL = 31;
const inShare = (path, s) => path === s.path || path.startsWith(s.path + "/");
/** What I may do in this place. */
function allowed(path) {
  if (scope.link) return scope.link.perms;
  return info.shares.find(s => !s.mine && inShare(path, s))?.perms ?? ALL;
}
const rights = p => {
  const v = [[VIEW, T("view")], [DOWNLOAD, T("download")], [EDIT, T("edit")], [SHARE, T("share")], [UPLOAD, T("upload")]].filter(x => p & x[0]).map(x => x[1]);
  return T("can {}", (v.length > 1 ? T("{} and {}", v.slice(0, -1).join(", "), v.at(-1)) : v[0]));
};

const menuNote = text => text && el("p", { class: "soft small" }, text);

const about = f => f.time !== undefined && (f.dir ? files(f.files) + ", " : "") + size(f.size) + (f.time ? " · " + date(f.time) : "");

function folderMenu(f) {
  const { path } = f, can = allowed(path);
  const theirs = !scope.token && info.shares.find(s => !s.mine && (inShare(path, s) || inShare(s.path, { path })));
  const own = theirs && theirs.path === path;
  return [
    menuNote(about(f)),
    menuNote(shareText(path)),
    !!(can & SHARE) && !(theirs && !inShare(path, theirs)) && item(T("Share…"), () => shareDialog([f])),
    !!(can & DOWNLOAD) && item(T("Download as ZIP"), download(path)),
    el("hr"),
    ...moveItems([f]),
    pasteItem(path),
    el("hr"),
    !scope.token && item(T("Recent changes"), at("changes", path)),
    !scope.token && item(T("Deleted files"), at("trash", path)),
    own && item(T("Leave the folder…"), () => leaveDialog(theirs), "red"),
    !own && !!(can & EDIT) && item(T("Move to trash…"), () => removeDialog([f]), "red"),
  ];
}

function fileMenu(f) {
  const can = allowed(f.path);
  return [
    menuNote(about(f)),
    menuNote(shareText(f.path)),
    !!(can & VIEW) && item(T("Open"), at("file", f.path)),
    !!(can & SHARE) && item(T("Share…"), () => shareDialog([f])),
    !!(can & DOWNLOAD) && item(T("Download"), download(f.path)),
    !scope.token && item(T("Previous versions"), () => details(f.path)),
    el("hr"),
    ...moveItems([f]),
    el("hr"),
    !!(can & EDIT) && !(scope.link && !scope.link.folder && !f.path.includes("/")) && item(T("Move to trash…"), () => removeDialog([f]), "red"),
  ];
}
const menuOf = f => f.dir ? folderMenu(f) : fileMenu(f);

function leaveDialog(s) {
  openDialog(T("Leave the folder “{}”?", base(s.path)),
    el("p", {}, T("It will disappear from your files and devices. {} and the others will still have it.", s.from.name)),
    el("div", { class: "foot" }, closeButton(T("Cancel")), action(T("Leave"), "danger", async () => {
      await api("unshare", null, { id: s.id });
      dialog.close();
      toast(T("The folder will disappear from your devices."));
      await go(at("files", parent(s.path)));
    })));
}

/** Space used: the bar appears only with a limit. */
const usage = (used, limit) => el("div", { class: "usage" },
  el("p", { class: "soft small" }, T("Used: {}{}", size(used), (limit === null ? "" : T(" of {}", size(limit))))),
  limit !== null && el("progress", { max: Math.max(limit, 1), value: used, class: used > limit * 0.9 && "full", "aria-label": T("Space used") }));

const order = (a, b) => b.dir - a.dir || a.name.localeCompare(b.name, LOCALE, { numeric: true });

/** Expanded folders; we remember them so that a refresh does not collapse anything. */
const opened = new Set();

async function treeView(path) {
  let list;
  try { list = await branch(path); }
  catch (e) {
    if (e.code !== 404) throw e;
    return [empty(T("This folder no longer exists."))];
  }
  const given = path || scope.token ? [] : info.links.filter(l => l.incoming && !l.dead);
  const more = given.length && el("section", {}, el("h2", { class: "soft small" }, T("Shared with you, only in the browser")), el("ul", { class: "tree" }, given.map(givenRow)));
  if (list || more) return [list, more];
  return [empty(path || scope.token ? T("This folder is empty.") : T("There are no files yet. They will appear when you install Broccolino on your computer and sign in there with your e-mail."))];
}

/** Files from another person that are not in the tree, because they may only be viewed or are single files. */
function givenRow(l) {
  const one = l.items.length === 1 && l.items[0], f = one || { name: Tn("{} item|{} items", l.items.length) };
  return el("li", {}, el("div", { class: "row" }, el("span", { class: "arrow" }),
    el("a", { class: "name", href: "#/from/" + l.token }, icon(one ? iconOf(one, one.dir) : "folder-shared"), el("span", {}, f.name)),
    el("span", { class: "soft small num" }, l.from.name),
    dots(f.name, () => [menuNote(T("From: {} · {}.", l.from.name, rights(l.perms))), item(T("Leave"), async () => { await api("unlink", null, { id: l.id }); await render(); }, "red")])));
}

const imageName = n => /\.(a?png|jpe?g|jfif|gif|webp|avif|bmp|ico)$/i.test(n);
const textName = n => /\.(md|markdown|txt|log|csv|json|ya?ml|toml|ini|conf|xml|html?|css|[jt]sx?|py|rs|sh|ps1|bat|sql|c|h|cpp|cs|java|go|php|lsp)$/i.test(n);
const iconOf = (f, shared) => f.dir ? shared ? "folder-shared" : "folder" : imageName(f.name) ? "image" : textName(f.name) ? "text" : "file";

/** The contents of a folder together with what is expanded in it. `null` when it is empty. */
async function branch(path) {
  const items = (await api("list", { path: path || undefined, link: scope.token })).sort(order);
  items.forEach(f => f.path = inside(path, f.name));
  if (!items.length) return null;
  const list = el("ul", { class: "tree" });
  let n = 0;
  // 500 items at a time, so that the browser does not choke on a folder with thousands of files.
  const more = el("li", { class: "more" }, action(T("Show more"), "quiet", () => add()));
  async function add() {
    const next = items.slice(n, n += 500);
    list.append(...await Promise.all(next.map(f => f.dir ? folderNode(f) : fileNode(f))));
    if (n < items.length) list.append(more); else more.remove();
  }
  await add();
  return list;
}

/** A row of the tree; `rows` remembers what is in it, because selecting works on rows. */
const rows = new WeakMap();
function row(f, arrow) {
  const shared = !scope.token && (info.shares.some(s => s.path === f.path) || info.links.some(l => !l.incoming && l.items.some(i => i.path === f.path)));
  const r = el("div", { class: "row" + (picked.has(f.path) ? " on" : "") }, arrow,
    el("a", { class: "name" + (f.dir ? " dir" : ""), href: at(f.dir ? "files" : "file", f.path), draggable: "false" }, icon(iconOf(f, shared)), el("span", {}, f.name, shared && el("span", { class: "hidden" }, T(" (shared)")))),
    el("span", { class: "soft small num" }, size(f.size)),
    el("span", { class: "soft small num wide" }, f.time ? day(f.time) : ""),
    dots(f.name, () => menuOf(f)));
  rows.set(r, f);
  return r;
}

async function folderNode(f) {
  const path = f.path;
  const arrow = el("button", { class: "arrow", type: "button", "aria-label": T("Contents: {}", f.name), onclick: () => flip(!opened.has(path)).catch(failed) }, icon("arrow"));
  const node = el("li", {}, row(f, arrow));
  async function flip(open) {
    if (open) opened.add(path); else opened.delete(path);
    arrow.setAttribute("aria-expanded", open);
    const kids = open && (await branch(path) || el("p", { class: "soft small none" }, T("empty")));
    if (open !== opened.has(path)) return; // it was clicked again in the meantime
    node.querySelector(":scope > ul, :scope > p")?.remove();
    if (kids) node.append(kids);
    countPicked();
  }
  arrow.setAttribute("aria-expanded", "false");
  if (opened.has(path)) await flip(true).catch(() => { opened.delete(path); arrow.setAttribute("aria-expanded", "false"); });
  return node;
}

const fileNode = f => el("li", {}, row(f, el("span", { class: "arrow" })));

/** Moving one or many items to the trash. */
function removeDialog(items) {
  const one = items.length === 1 && items[0], dirs = items.some(f => f.dir);
  const what = one ? T("“{}”", base(one.path)) : Tn("{} item|{} items", items.length);
  const shared = !scope.token && items.some(f => info.shares.some(s => inShare(f.path, s) || inShare(s.path, f)));
  const keep = info && !scope.token && Tn("{} day|{} days", Math.round(info.keep.deleted / 86400));
  openDialog(one ? T("Move {} to the trash?", what) : Tn("Move {} item to the trash?|Move {} items to the trash?", items.length),
    el("p", {}, one ? T("It will disappear from the server and all devices") : T("They will disappear from the server and all devices"), shared ? T(", also for the people it is shared with") : "", ".", keep && (one ? T(" It will stay in the trash for ") : T(" They will stay in the trash for ")) + keep + "."),
    dirs && !scope.token && el("p", {}, T("Devices connected exactly with the folder being deleted, or with a part of it, will keep their files but stop synchronizing them.")),
    el("div", { class: "foot" }, closeButton(T("Cancel")), action(T("Move to trash"), "danger", async () => {
      await api("delete", null, { paths: items.map(f => f.path), link: scope.token });
      dialog.close();
      dropEditor();
      toast(T("Moved to trash: {}.", (one ? base(one.path) : what)));
      // What was open has been deleted, or something only seen on the list.
      const here = route().path, gone = items.find(f => inShare(here, f));
      if (gone) await go(at("files", parent(gone.path))); else await render();
    })));
}

/** A long list, 500 rows at a time, so that the browser does not choke on a folder with thousands of files. */
function long(items, row) {
  const list = el("ul", { class: "card rows" }), box = el("div", {}, list);
  let n = 0;
  const more = el("p", {}, action(T("Show more"), "quiet", () => add()));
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
    el("p", { class: "soft small" }, T("Previous versions are kept for {}.", Tn("{} day|{} days", Math.round(v.keep / 86400)))),
    el("ul", { class: "rows" }, v.items.map(x => el("li", {},
      el("span", { class: "name" }, date(x.time), x.until === null && el("strong", {}, T(" – current")),
        el("span", { class: "sub soft small" }, size(x.size) + ", " + x.device + (x.path === path ? "" : T(", then: {}", x.path)))),
      el("span", { class: "actions" },
        el("a", { class: "button quiet", href: download(path, x.until === null ? undefined : x.rev), download: true }, T("Download")),
        x.until !== null && action(T("Restore"), "quiet", async () => {
          await api("restore", null, { path, rev: x.rev });
          toast(T("The version from {} was restored. It will reach all devices.", date(x.time)));
          if (solo) return details(path);
          dialog.close();
          await render();
        })),
    ))),
    el("div", { class: "foot" }, closeButton()));
}

async function recentView(dir) {
  const items = await api("recent", { path: dir });
  if (!items.length) return [empty(T("There have been no changes yet."))];
  return [long(items, r => el("li", {},
    el("span", { class: "name" }, r.path,
      el("span", { class: "sub soft small" }, (r.size === null ? T("deleted") : r.from ? T("moved from: {}", r.from) : T("saved, {}", size(r.size))) + " · " + r.device)),
    el("span", { class: "soft small num" }, ago(r.time)),
  ))];
}

async function trashView(dir) {
  const t = await api("trash", { path: dir });
  if (!t.items.length) return [empty(T("The trash is empty."))];
  const total = t.items.reduce((a, v) => a + v.size, 0);
  const restore = async path => {
    const r = await api("restore", null, { path });
    toast(T("Restored: {}. They will reach all devices.", files(r.count)));
    await render();
  };
  // Files from the same folder together, so that the whole folder can be restored.
  const groups = new Map();
  for (const v of t.items) {
    const d = parent(v.path);
    if (!groups.has(d)) groups.set(d, []);
    groups.get(d).push(v);
  }
  return [
    el("div", { class: "bar" },
      el("p", { class: "soft" }, T("{}, {}. Deleted files disappear {}.", files(t.items.length), size(total), Tn("after {} day|after {} days", Math.round(t.keep / 86400)))),
      action(T("Empty trash"), "quiet", () => openDialog(dir ? T("Permanently delete what was in the folder “{}”?", base(dir)) : T("Empty the whole trash?"),
        el("p", {}, T("This will disappear from the server for good: {} ({}). It cannot be undone.", files(t.items.length), size(total))),
        el("div", { class: "foot" }, closeButton(T("Cancel")), action(T("Delete permanently"), "danger", async () => {
          const r = await api("empty_trash", null, { path: dir });
          dialog.close();
          toast(T("Deleted from the trash: {}.", files(r.count)));
          await render();
        }))))),
    ...[...groups].sort((a, b) => a[0].localeCompare(b[0], LOCALE, { numeric: true })).slice(0, 200).map(([dir, list]) => el("section", {},
      dir && el("div", { class: "bar" }, el("h2", { class: "name" }, dir), action(T("Restore folder"), "quiet", () => restore(dir))),
      long(list, v => el("li", {},
        el("span", { class: "name" }, base(v.path), el("span", { class: "sub soft small" }, T("deleted {} · disappears in {}", date(v.until), Tn("{} day|{} days", daysLeft(v, t.keep))))),
        el("span", { class: "soft small num wide" }, size(v.size)),
        action(T("Restore"), "quiet", () => restore(v.path)),
      )))),
    groups.size > 200 && el("p", { class: "soft" }, T("Showing 200 of {} folders.", groups.size)),
  ];
}

// ---- account ----

async function accountPage() {
  const a = await api("me");
  const [oldRow, old] = input(T("Current password"), { type: "password", autocomplete: "current-password", required: true });
  const [passRow, pass] = newPassword(T("New password"));
  return [
    pathLine("", T("Account")),
    el("div", { class: "who" }, avatar(me.avatar), el("div", { class: "name" }, el("strong", {}, me.name), el("span", { class: "sub soft small" }, me.email + (me.admin ? T(" · administrator") : ""))),
      action(T("Change picture"), "quiet", avatarDialog)),
    usage(a.used, a.limit),
    el("section", {}, el("h2", {}, T("My devices")),
      a.devices.length ? el("ul", { class: "card rows" }, a.devices.map(d => el("li", {},
        el("span", { class: "name" }, d.name, el("span", { class: "sub soft small" }, T("{} · added {}", (d.online ? T("connected now") : T("last seen: {}", ago(d.seen))), date(d.created)))),
        action(T("Disconnect"), "quiet", () => openDialog(T("Disconnect “{}”?", d.name),
          el("p", {}, T("This device will lose access to the account. The files it already has on its disk will stay there. To connect it again, the password will be needed.")),
          el("div", { class: "foot" }, closeButton(T("Cancel")), action(T("Disconnect device"), "danger", async () => {
            await api("remove_device", null, { id: d.id });
            dialog.close();
            await render();
          })))),
      ))) : el("p", { class: "soft" }, T("No devices are signed in to this account yet.")),
      me.owner && el("p", { class: "soft small" }, T("Devices connected earlier with the server key still work, but they are not on this list."))),
    el("section", {}, el("h2", {}, T("Network drive (WebDAV)")),
      el("p", {}, T("Your files as a drive in Explorer, Finder or a phone app, without installing Broccolino. Files deleted this way go to the trash too.")),
      copied(T("Address"), davUrl()),
      el("p", {}, T("Sign in with your e-mail and the password of your account. After you change the password, the drive will ask for the new one.")),
      ...davHelp(),
      el("div", { class: "bar" }, el("p", {}, T("For another person's computer or only for reading you can create a separate password. It can be removed at any time.")), action(T("Separate password"), "quiet", davDialog)),
      a.dav.length > 0 && el("ul", { class: "card rows" }, a.dav.map(d => el("li", {},
        el("span", { class: "name" }, d.name, el("span", { class: "sub soft small" }, (d.read_only ? T("read only") : T("read and write")) + " · " + (d.seen ? T("last seen: {}", ago(d.seen)) : T("not used yet")))),
        action(T("Delete"), "quiet", () => openDialog(T("Delete the access “{}”?", d.name),
          el("p", {}, T("Programs that use this password will lose access to the files at once.")),
          el("div", { class: "foot" }, closeButton(T("Cancel")), action(T("Delete access"), "danger", async () => {
            await api("remove_dav", null, { id: d.id });
            dialog.close();
            await render();
          })))))))),
    el("section", {}, el("h2", {}, T("Password change")), el("div", { class: "card narrow" }, form(T("Change password"), async () => {
      await api("password", null, { old: old.value, password: pass.value });
      toast(T("Password changed. Connected computers keep working."));
      await render();
    }, oldRow, passRow))),
  ];
}

/** A new network drive password. It is shown only once. */
const davUrl = () => location.origin + "/dav/";
const davHelp = () => [
  el("p", { class: "soft small" }, T("Windows: Explorer → This PC → Map network drive → enter the address. Mac: Finder → Go → Connect to Server.")),
  location.protocol !== "https:" && el("p", { class: "soft small" }, T("Windows connects only with an https:// address, so open the panel through your domain and use its address.")),
];
/** A value that can only be read, with a button that copies it. */
function copied(label, value) {
  const [line, box] = input(label, { value, readonly: true, onfocus: e => e.target.select() });
  return el("div", { class: "copied" }, line, action(T("Copy"), "quiet", () => copy(value, T("Copied."), box)));
}

function davDialog() {
  const [nameRow, name] = input(T("What is this password for?"), { required: true, maxlength: 60, placeholder: T("e.g. laptop or phone"), autocomplete: "off" });
  const only = el("input", { type: "checkbox" });
  openDialog(T("New access to the network drive"), form(T("Create password"), async () => {
    const r = await api("add_dav", null, { name: name.value, read_only: only.checked });
    await render();
    openDialog(T("Network drive details"),
      copied(T("Address"), davUrl()), copied(T("User"), r.email), copied(T("Password"), r.password),
      el("p", { class: "error" }, T("The password cannot be read later. Enter it now or save it in a password manager.")),
      ...davHelp(),
      el("div", { class: "foot" }, closeButton(T("Done"))));
  }, nameRow, el("label", { class: "choice" }, only, el("span", {}, T("Read only"), el("span", { class: "sub soft small" }, T("nobody can change or delete anything with this password"))))),
  el("div", { class: "foot" }, closeButton(T("Cancel"))));
}

// ---- administration ----

const GB = 1e9;

function select(label, options, value) {
  const s = el("select", {}, options.map(([v, t]) => el("option", { value: v, selected: v === value }, t)));
  return [el("label", {}, label, s), s];
}

/** A link for setting a password; shown only once, because the server remembers just its hash. */
function showLink(email, r) {
  const url = location.origin + "/#/password/" + r.code;
  const box = el("input", { value: url, readonly: true, onfocus: e => e.target.select(), "aria-label": T("Link for setting a password") });
  openDialog(T("Link for setting a password"),
    el("p", {}, r.sent === true ? T("It was sent to {}. You can also pass it on yourself:", email) : T("Give this link to the person with the address {}:", email)),
    typeof r.sent === "string" && el("p", { class: "error" }, T("The e-mail could not be sent: {}", r.sent)),
    box, el("p", { class: "soft small" }, T("It works for 7 days and only once. Whoever has it can set the password of this account.")),
    el("div", { class: "foot" }, closeButton(), action(T("Copy"), "", async () => {
      box.focus();
      box.select();
      // Without HTTPS the browser does not offer the newer way of copying.
      if (navigator.clipboard) await navigator.clipboard.writeText(url); else document.execCommand("copy");
      toast(T("Link copied."));
    })));
}

function userDialog(u, mine) {
  const [mailRow, mail] = input("E-mail", { type: "email", required: true, value: u?.email });
  const [nameRow, name] = input(T("Name"), { maxlength: 80, value: u?.name });
  const [rankRow, rank] = select(T("Role"), [["user", T("User")], ["admin", T("Administrator")]], u?.admin ? "admin" : "user");
  const [quotaRow, quota] = input(T("Space in GB (empty: no limit)"), { inputmode: "decimal", pattern: "[0-9]+([.,][0-9]+)?", title: T("A number, e.g. 50"), autocomplete: "off", value: u && u.quota !== null ? String(u.quota / GB).replace(".", ",") : "" });
  const adjust = () => { quotaRow.hidden = rank.value === "admin"; };
  rank.addEventListener("change", adjust);
  adjust();
  const values = blocked => ({ id: u?.id, email: mail.value, name: name.value, admin: rank.value === "admin", quota: quota.value === "" ? null : Math.round(Number(quota.value.replace(",", ".")) * GB), blocked });
  const save = async v => { await api("admin/edit_user", null, v); dialog.close(); await render(); };
  openDialog(u ? u.name : T("New user"),
    form(u ? T("Save") : T("Create account"), async () => {
      if (u) return save(values(u.blocked));
      const r = await api("admin/add_user", null, values(false));
      await render();
      showLink(mail.value, r);
    }, mailRow, nameRow, !mine && rankRow, quotaRow, !u && el("p", { class: "soft small" }, T("This person will set the password through a one-time link."))),
    el("div", { class: "foot" }, closeButton(T("Cancel")),
      u && action(T("Password link"), "quiet", async () => showLink(u.email, await api("admin/link", null, { id: u.id }))),
      u && !mine && action(u.blocked ? T("Unblock") : T("Block"), "quiet", () => save({ ...u, blocked: !u.blocked })),
      u && !mine && action(T("Delete…"), "danger", () => openDialog(T("Delete the account {}?", u.email),
        el("p", {}, T("All files of this account on the server will disappear, together with the trash and versions ({}). It cannot be undone. Files downloaded to its devices will stay there.", size(u.used))),
        el("p", { class: "soft" }, T("If you only want to take access away, block the account.")),
        el("div", { class: "foot" }, closeButton(T("Cancel")), action(T("Delete account and files"), "danger", async () => {
          await api("admin/delete_user", null, { id: u.id });
          dialog.close();
          toast(T("The account {} was deleted.", u.email));
          await render();
        })))),
    ));
}

async function mailDialog() {
  const m = await api("admin/mail");
  const [hostRow, host] = input(T("Mail server (SMTP)"), { required: true, value: m?.host, placeholder: "smtp.example.com" });
  const [secRow, sec] = select(T("Encryption"), [["tls", "TLS (port 465)"], ["starttls", "STARTTLS (port 587)"], ["none", T("none – only in your own network")]], m?.security || "tls");
  const [portRow, port] = input("Port", { type: "number", min: 1, max: 65535, required: true, value: m?.port || 465 });
  sec.addEventListener("change", () => { port.value = { tls: 465, starttls: 587, none: 25 }[sec.value]; });
  const [userRow, user] = input("Login", { autocomplete: "off", value: m?.user });
  const [passRow, pass] = input(m?.has_password ? T("Password (empty: no change)") : T("Password"), { type: "password", autocomplete: "new-password" });
  const [fromRow, from] = input(T("Sender"), { required: true, value: m?.from, placeholder: "broccolino@example.com" });
  const [addrRow, addr] = input(T("Panel address in links"), { type: "url", required: true, value: m?.address || location.origin });
  openDialog(T("Sending e-mails"),
    el("p", { class: "soft" }, T("Needed for invitations and for recovering passwords. Before saving, the server will send a test message to {}.", me.email)),
    form(T("Send a test and save"), async () => {
      await api("admin/mail", null, { host: host.value, port: Number(port.value), security: sec.value, user: user.value, password: pass.value, from: from.value, address: addr.value });
      dialog.close();
      toast(T("Mail works. The test message is at {}.", me.email));
      await render();
    }, hostRow, secRow, portRow, userRow, passRow, fromRow, addrRow),
    el("div", { class: "foot" }, closeButton(T("Cancel")), m && action(T("Turn mail off"), "quiet", async () => {
      await api("admin/mail", null, { off: true });
      dialog.close();
      await render();
    })));
}

async function adminPage() {
  if (!me.admin) return [empty(T("This page is only for administrators."))];
  const [a, m] = await Promise.all([api("admin/users"), api("admin/mail")]);
  const rank = u => u.owner ? T("server owner") : u.admin ? T("administrator") : T("user");
  return [
    pathLine("", T("Administration")),
    el("div", { class: "bar" }, el("h2", {}, T("Users")), action(T("Add user"), "", () => userDialog())),
    el("ul", { class: "card rows" }, a.users.map(u => el("li", { class: "person" + (u.blocked ? " soft" : "") }, avatar(u.avatar),
      el("span", { class: "name" },
        el("button", { class: "link", type: "button", disabled: u.owner && u.id !== a.me, onclick: () => userDialog(u, u.id === a.me) }, u.name),
        el("span", { class: "sub soft small" }, u.email + " · " + rank(u)
          + (u.blocked ? T(" · blocked") : u.active ? u.seen ? T(" · active: {}", ago(u.seen)) : "" : T(" · has not set a password yet")))),
      el("span", { class: "quota soft small num" }, size(u.used) + (u.admin || u.quota === null ? "" : " / " + size(u.quota)),
        !u.admin && u.quota !== null && el("progress", { max: Math.max(u.quota, 1), value: u.used, class: u.used > u.quota * 0.9 && "full", "aria-label": T("Space used") })),
      (!u.owner || u.id === a.me) && action(T("Change"), "quiet", () => userDialog(u, u.id === a.me)),
    ))),
    el("p", { class: "soft small end" }, T("Data of all accounts on the server's disk: {}, including the trash and previous versions. An administrator does not see other people's files.", size(a.disk))),
    el("section", {}, el("h2", {}, T("Mail")), el("div", { class: "bar" },
      el("p", {}, m ? T("The server sends e-mails through {}.", m.host) : T("Turned off. Without it, a user who forgets the password has to ask you for a link.")),
      action(m ? T("Change") : T("Set up"), "quiet", mailDialog))),
    el("section", {}, el("h2", {}, T("Appearance")), el("div", { class: "bar" },
      el("p", {}, T("The name, logo and colours of your company, for everyone who uses this server.")),
      action(T("Change"), "quiet", brandDialog))),
    backupSection(a.backup),
    el("section", {}, el("h2", {}, T("Server version: {}", me.version)),
      el("p", {}, el("a", { href: "https://github.com/damiankozuszek/broccolino/releases/tag/v" + me.version, target: "_blank", rel: "noopener noreferrer" }, T("What is new")))),
  ];
}

/** The state of the backup server. As long as it is on the screen, it is asked for again every few seconds. */
function backupSection(first) {
  const bar = el("div", { class: "bar" }), box = el("section", {}, el("h2", {}, T("Backup server")), bar);
  const draw = b => bar.replaceChildren(...[
    el("p", {}, !b ? T("Not connected. A second computer can keep an always current copy of this server. The manual describes how to start it.")
      : b.current ? T("The copy is up to date.")
      : b.online ? T("Copying. Left: {}.", size(b.left))
      : b.last ? T("There is no connection. The last complete copy is from {}.", date(b.last))
      : T("There is no connection, and the copy has never been complete."),
      b && b.current && el("span", { class: "soft small" }, el("br"), !b.version ? T("The backup server has an older version. Update it by hand once, and later it will update itself.")
        : [T("Version of the backup server: {}", b.version), b.trouble && el("br"), b.trouble && T("It could not be updated to version {}: {}", me.version, b.trouble)])),
    b && !b.online && action(T("Forget"), "quiet", async () => { await api("admin/forget_backup", null, {}); draw(null); }),
  ].filter(Boolean));
  draw(first);
  const again = async () => {
    if (!box.isConnected) return;
    try { draw((await api("admin/users")).backup); } catch { /* the next time */ }
    setTimeout(again, 5000);
  };
  setTimeout(again, 5000);
  return box;
}

// ---- navigation ----

/** What the address shows: `#/view/path`, and in files from another person `#/from/TOKEN/view/path`. */
function route() {
  let parts = location.hash.replace(/^#\/?/, "").split("/"), token = publicToken;
  // Addresses from before version 0.6 had Polish names; links in old e-mails and older programs still use them.
  if (OLD[parts[0]]) parts[0] = OLD[parts[0]];
  if (parts[0] === "from" && OLD[parts[2]]) parts[2] = OLD[parts[2]];
  if (!publicToken && parts[0] === "from") [, token, ...parts] = parts;
  const [tab = "", ...rest] = parts;
  return { token, tab: tab || "files", path: rest.map(decodeURIComponent).join("/") };
}
const OLD = { zmiany: "changes", udostepnione: "shares", kosz: "trash", konto: "account", szukaj: "search", plik: "file", pliki: "files", od: "from" };
const publicToken = location.pathname.match(/^\/s\/([0-9a-z]+)$/)?.[1];

let turn = 0, listHash = null;
async function render() {
  if (solo) return void await loadInfo();
  const mine = ++turn;
  const { token, tab, path } = route();
  let view;
  let mood = "ok", full = tab === "file";
  if (full && !document.body.classList.contains("viewing")) cameFrom = listHash === null ? null : { hash: listHash, y: scrollY };
  if (!full) listHash = location.hash || "#/";
  clearPicked();
  try {
    if (token) {
      const link = await api("link", { link: token });
      if (mine !== turn) return;
      if (link.locked) return void lockedGate(token);
      scope = { token, page: !!publicToken, link };
    } else {
      scope = { token: undefined, page: false, link: null };
      await loadInfo();
    }
    const special = { account: accountPage, admin: adminPage, shares: sharedPage, search: () => searchPage(path) }[token ? "" : tab];
    if (special) {
      document.title = { account: T("Account"), admin: T("Administration"), shares: T("Shares"), search: path ? T("Search: {}", path) : T("Search") }[tab] + " – " + APP;
      view = await special();
    } else if (tab === "file") {
      view = await fileView(path);
    } else if (token && !path && !scope.link.folder && scope.link.count === 1 && scope.link.perms & VIEW) {
      const [f] = await api("list", { link: token });
      view = f.dir ? await page("files", "") : await fileView(f.name);
      full = !f.dir;
    } else if (token && !(scope.link.perms & VIEW)) {
      view = [pathLine("")].concat(dropBox());
    } else {
      view = await page(token ? "files" : tab, path);
    }
  } catch (e) {
    if (e.code === 401) return;
    mood = "bad";
    view = [empty(el("p", {}, e.message), e.code !== 410 && action(T("Try again"), "", render))];
  }
  // A slower answer to an earlier click must not replace a newer view.
  if (mine !== turn) return;
  feel(mood);
  dropEditor();
  document.body.classList.toggle("viewing", full);
  main.replaceChildren(...view.filter(Boolean));
  view.ready?.();
  if (!full && cameFrom) {
    if (cameFrom.hash === listHash) scrollTo(0, cameFrom.y);
    cameFrom = null;
  }
}

async function start() {
  if (publicToken) {
    $("top").hidden = false;
    $("me").hidden = true;
    return render();
  }
  const code = location.hash.match(/^#\/(?:password|haslo)\/([0-9a-f]+)$/);
  if (code) return codeGate(code[1]);
  if (/^#\/(window|okno)\//.test(location.hash)) return openWindow();
  let st;
  try { st = await api("state"); } catch { return signIn(); }
  if (!st.user) return signIn();
  me = st.user;
  me.window = st.window;
  me.version = st.version;
  const own = st.window && !!sessionStorage.window;
  document.body.classList.toggle("window", own);
  document.body.classList.toggle("solo", !!solo);
  $("top").hidden = own;
  $("me").replaceChildren(avatar(me.avatar));
  $("me").title = me.name;
  $("top").querySelector(".brand").title = T("Version {}", st.version);
  await render();
  if (solo) await showSolo(solo.what, solo.paths);
}
window.addEventListener("hashchange", () => {
  if (keepEditing()) return;
  dialog.close();
  popup.hidePopover();
  if (/^#\/(password|haslo|window|okno)\//.test(location.hash) || (!me && !publicToken)) return start();
  render();
  window.scrollTo(0, 0);
});
