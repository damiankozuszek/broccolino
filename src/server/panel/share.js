"use strict";
// Sharing: with a person from this server or with anyone who gets the link.

/** A public link, or a share visible only in the panel, that covers exactly these items. */
const linksOf = items => scope.token ? [] : info.links.filter(l => !l.incoming && l.items.length === items.length && items.every(f => l.items.some(i => i.path === f.path)));

/** Who else sees this file or folder. */
function shareText(path) {
  if (scope.token) return null;
  const s = info.shares.find(s => inShare(path, s)), out = [];
  if (s && !s.mine) out.push(T("Shared by: {} · {}. It does not take up your space.", s.from.name, rights(s.perms)));
  const who = s ? s.guests.map(g => g.name + " (" + rights(g.perms) + ")") : [];
  for (const l of info.links.filter(l => !l.incoming && !l.dead && l.items.some(i => i.path && inShare(path, i)))) who.push((l.guest ? l.guest.name : T("public link")) + " (" + rights(l.perms) + ")");
  if (who.length) out.push(T("You share it with: {}.", who.join(", ")));
  return out.join(" ") || null;
}
const shareLine = path => path && shareText(path) && el("p", { class: "soft small" }, shareText(path));

/** A field that finds a person by a few letters of the name or by the whole address. */
function personField(known) {
  const [row, text] = input(T("Name or the full e-mail of the person"), { type: "search", autocomplete: "off", spellcheck: "false", value: known?.name });
  const list = el("div", { class: "found", role: "group", "aria-label": T("Matching people"), "aria-live": "polite" });
  let chosen = null, found = [], timer, asked = 0;
  const choose = p => { chosen = p; text.value = p.name; list.replaceChildren(el("p", { class: "soft small" }, T("Selected: {} · {}", p.name, p.email))); };
  const search = async () => {
    const mine = ++asked, q = text.value.trim();
    const r = q.length < 2 ? [] : await api("people", { q });
    if (mine !== asked) return; // something else was typed in the meantime
    found = r;
    list.replaceChildren(...(r.length ? r.map(p => el("button", { type: "button", class: "quiet", onclick: () => choose(p) }, avatar(p.avatar), el("span", { class: "name" }, p.name), el("span", { class: "soft small" }, p.email)))
      : q.length < 2 ? [] : [el("p", { class: "soft small" }, T("Nobody matches."))]));
  };
  text.addEventListener("input", () => { chosen = null; found = []; asked++; clearTimeout(timer); timer = setTimeout(() => search().catch(failed), 200); });
  const get = async () => {
    if (!chosen) { clearTimeout(timer); await search(); if (found.length === 1) choose(found[0]); }
    if (!chosen) throw new Error(found.length ? T("Choose a person from the list.") : T("There is no such person on this server."));
    return chosen;
  };
  if (known) choose(known);
  return [el("div", {}, row, list), get];
}

/** Copies text we still have to wait for. Safari allows it only right after a click. */
async function copy(promise, done, box = dialog.querySelector(".address")) {
  const wait = Promise.resolve(promise);
  try {
    if (navigator.clipboard && window.ClipboardItem) {
      const blob = wait.then(t => new Blob([t], { type: "text/plain" }));
      blob.catch(() => {}); // `await wait` below will report the same error
      await navigator.clipboard.write([new ClipboardItem({ "text/plain": blob })]);
      return toast(done);
    }
  } catch { /* we will try the older way */ }
  const text = await wait;
  try {
    if (navigator.clipboard) { await navigator.clipboard.writeText(text); return toast(done); }
  } catch { /* as above */ }
  if (box) { box.value = text.replaceAll("\n", " "); box.select(); } // the window should contain exactly what was to be copied
  // Without HTTPS the browser does not offer the newer way of copying.
  toast(box && !text.includes("\n") && document.execCommand("copy") ? done : T("The browser does not allow copying. Select and copy the address from the window."));
}

/** The addresses of a link: the page with files, just the image, or just the download. */
const linkUrl = l => location.origin + "/s/" + l.token;
const directUrl = (l, what, name) => linkUrl(l) + "/" + what + "/" + encodeURIComponent(name);

const DAY = 86400;
const untilText = l => l.dead ? T("expired {}", date(l.until)) : l.until ? T("until {}", date(l.until)) : T("no expiry");

/** The sharing dialog. `edit`: an existing share that is being changed. */
async function shareDialog(items, edit) {
  if (!scope.token) await loadInfo();
  const dirs = items.some(f => f.dir), single = items.length === 1 && items[0], images = items.filter(f => !f.dir && imageName(f.name));
  const limit = items.reduce((a, f) => a & allowed(f.path), ALL);
  const again = async () => { await render(); await shareDialog(items); };
  let perms = edit ? edit.perms : VIEW | DOWNLOAD & limit;
  let saved = edit?.token && !edit.guest ? edit : null;

  // With whom?
  const kind = (value, label, hint) => {
    const i = el("input", { type: "radio", name: "kind", value, checked: (value === "link") === !!(edit?.token && !edit.guest), onchange: () => adjust() });
    return [el("label", { class: "choice" }, i, el("span", {}, label, el("span", { class: "sub soft small" }, hint))), i];
  };
  const [userRow] = kind("user", T("Another user"), T("a person who has an account on this server"));
  const [linkRow, linkRadio] = kind("link", T("Public link"), T("anyone you give the address to"));
  const [personRow, person] = personField(edit?.guest || (edit && !edit.token ? edit : null));

  // What do you allow?
  const box = (bit, label) => {
    const i = el("input", { type: "checkbox", disabled: !(limit & bit), onchange: () => { toggle(bit, i.checked); adjust(); } });
    return { bit, i, row: el("label", { class: "choice" }, i, el("span", {}, label)) };
  };
  const boxes = [box(VIEW, T("Can view")), box(DOWNLOAD, T("Can download")), box(EDIT, T("Can edit")), box(SHARE, T("Can share")), dirs && box(UPLOAD, T("Can upload"))].filter(Boolean);
  function toggle(bit, on) {
    perms = on ? perms | bit : perms & ~bit;
    // Downloading and editing make no sense without viewing, and editing covers new files too.
    if (on && bit & (DOWNLOAD | EDIT)) perms |= VIEW;
    if (on && bit === EDIT) perms |= UPLOAD;
    if (!on && bit === VIEW) perms &= ~(DOWNLOAD | EDIT);
    if (!on && bit === UPLOAD) perms &= ~EDIT;
  }
  const note = el("p", { class: "soft small" });

  // A public link.
  const address = el("input", { class: "address", readonly: true, "aria-label": T("Link address"), onfocus: e => e.target.select() });
  const [passRow, pass] = input(T("Link password{}", (saved?.password ? T(" (empty: no change)") : T(" (optional)"))), { type: "text", autocomplete: "off", maxlength: 200 });
  // The field shows the full days left; untouched, it keeps the exact expiry of an existing link.
  const left = saved ? saved.until ? String(Math.max(0, Math.ceil((saved.until - Date.now() / 1000) / DAY))) : "" : "90";
  const [untilRow, until] = input(saved ? T("Days left (empty: no expiry)") : T("Days it works (empty: no expiry)"), { inputmode: "numeric", autocomplete: "off", maxlength: 5, value: left });
  const noPass = saved?.password && el("label", { class: "choice" }, el("input", { type: "checkbox" }), el("span", {}, T("Remove the current password")));
  let last = null;
  async function save() {
    const now = JSON.stringify([perms, pass.value, until.value, noPass && noPass.firstChild.checked]);
    if (saved && last === now) return saved;
    const days = until.value.trim();
    if (days && !/^[1-9]\d*$/.test(days) && !(saved && days === left)) throw new Error(T("The number of days must be greater than zero. An empty field means no expiry."));
    const time = !days ? null : saved?.until && days === left && !last ? saved.until : Math.floor(Date.now() / 1000) + days * DAY;
    saved = await api("link", null, {
      id: saved?.id, paths: items.map(f => f.path), link: scope.token, perms: perms & ~SHARE, until: time,
      password: pass.value || (noPass && noPass.firstChild.checked ? "" : undefined),
    });
    last = now;
    address.value = linkUrl(saved);
    address.hidden = false;
    if (!scope.token) info.links = await api("links");
    return saved;
  }
  address.hidden = !saved;
  if (saved) address.value = linkUrl(saved);
  const err = el("p", { class: "error", role: "alert" });
  const copyLink = async (text, done) => {
    err.textContent = "";
    try { await copy(save().then(text), done); } catch (e) { err.textContent = e.message; }
  };
  const page = () => copyLink(linkUrl, T("Link copied."));
  const openCopy = () => copyLink(l => images.map(f => directUrl(l, "open", f.name)).join("\n"), images.length > 1 ? T("Image addresses copied.") : T("Image address copied."));
  const getCopy = () => copyLink(l => directUrl(l, "get", single ? single.dir ? single.name + ".zip" : single.name : "Broccolino.zip"), T("Download link copied."));
  const keep = async () => {
    err.textContent = "";
    try { await save(); } catch (e) { err.textContent = e.message; return; }
    toast(T("Link changes saved."));
    dialog.close();
    await render();
  };
  const forLink = el("div", {}, address, err,
    untilRow, passRow, noPass,
    el("div", { class: "foot" }, closeButton(), edit && action(T("Save"), "quiet", keep), el("span", { class: "split" }, action(T("Copy link"), "", page),
      el("button", { type: "button", "aria-haspopup": "menu", "aria-expanded": "false", "aria-label": T("Other kinds of link"), onclick: e => openMenu(e.currentTarget, [
        !!(perms & VIEW) && item(T("Copy link to view"), page),
        !!(perms & VIEW) && images.length > 0 && item(T("Copy link that opens in the browser"), openCopy),
        !!(perms & DOWNLOAD) && item(T("Copy link to download"), getCopy),
        !(perms & VIEW) && item(T("Copy link for uploading files"), page),
      ]) }, icon("arrow")))));

  // Another person.
  const forUser = form(T("Send"), async () => {
    const who = await person();
    await api("share", null, { paths: items.map(f => f.path), link: scope.token, user: who.id, perms: dirs ? perms : perms & ~UPLOAD });
    toast(T("{} – shared with: {}.", (single ? T("“{}”", single.name) : T("Selected items")), who.name));
    if (scope.token) dialog.close(); else await again();
  });
  forUser.id = "send";
  personRow.querySelector("input").setAttribute("form", "send");
  forUser.classList.add("send");
  forUser.lastChild.before(closeButton());

  function adjust() {
    const pub = linkRadio.checked;
    for (const b of boxes) {
      if (b.bit === SHARE) b.row.hidden = pub;
      b.i.checked = !!(perms & b.bit);
    }
    forLink.hidden = !pub;
    forUser.hidden = personRow.hidden = pub;
    const only = (perms & (VIEW | DOWNLOAD)) === VIEW, drop = !(perms & VIEW) && perms & UPLOAD;
    note.textContent = drop ? T("Upload only: this person will add files to the folder but will not see what is in it.")
      : only ? T("Without downloading, the files are visible only in the browser. Still, whatever is on the screen can always be copied, even with a photo of it.")
        : pub ? "" : dirs && !scope.token ? T("The folder will appear next to this person's own ones, on their computer too. It takes up only your space.") : T("This person will find it in their panel, below the list of files.");
  }
  adjust();

  // Who already has access.
  const have = scope.token || edit ? [] : [
    ...(single && single.dir ? info.shares.filter(s => s.path === single.path).flatMap(s => s.guests.map(g => ({ ...g, share: s.id }))) : []),
    ...linksOf(items)];
  openDialog((edit ? T("Change sharing: ") : T("Share: ")) + (single ? single.name : Tn("{} item|{} items", items.length)),
    have.length > 0 && el("ul", { class: "rows" }, have.map(h => accessRow(h, items, again))),
    el("fieldset", {}, el("legend", {}, T("With whom?")), userRow, personRow, linkRow),
    el("fieldset", {}, el("legend", {}, T("Permissions")), boxes.map(b => b.row), note),
    forUser, forLink);
}

/** One person or link from the list of those who have access. */
function accessRow(h, items, again, title) {
  const who = h.token ? h.guest?.name || T("Public link") : h.name;
  const more = [rights(h.perms), h.token && !h.guest && untilText(h), h.password && T("with a password")].filter(Boolean).join(" · ");
  return el("li", { class: "person" }, h.token && !h.guest ? el("span", { class: "avatar globe", "aria-hidden": "true" }, "://") : avatar((h.guest || h).avatar),
    el("span", { class: "name" }, title || who, el("span", { class: "sub soft small" }, (title && !(h.token && !h.guest) ? who + " · " : "") + more)),
    dots(who, () => [
      h.token && !h.guest && item(T("Copy link"), () => copy(linkUrl(h), T("Link copied."))),
      h.token && !h.guest && item(T("Open"), linkUrl(h)),
      !h.from && item(T("Change…"), () => shareDialog(items, h)),
      item(h.token && !h.guest ? T("Delete link") : T("Take access away"), async () => {
        await (h.token ? api("unlink", null, { id: h.id }) : api("unshare", null, { id: h.share, user: h.id }));
        toast(h.token && !h.guest ? T("The link no longer works.") : T("{} no longer has access.", who));
        await again();
      }, "red"),
    ]));
}

/** The shares page: with people, with public links, and what was shared with me. */
async function sharedPage() {
  const names = l => l.items.map(i => i.name).slice(0, 3).join(", ") + (l.items.length > 3 ? T(" and {} more", (l.items.length - 3)) : "") + (l.items.every(i => i.gone) ? T(" (these files no longer exist)") : "");
  const itemsOf = l => l.items.map(i => ({ ...i, path: i.path || i.name }));
  const people = [
    ...info.shares.flatMap(s => s.guests.map(g => accessRow({ ...g, share: s.id }, [{ path: s.path, name: base(s.path), dir: true }], render, s.path))),
    ...info.links.filter(l => !l.incoming && l.guest).map(l => accessRow(l, itemsOf(l), render, names(l)))];
  const open = info.links.filter(l => !l.incoming && !l.guest).map(l => accessRow(l, itemsOf(l), render, names(l)));
  const given = [
    ...info.shares.filter(s => !s.mine).map(s => el("li", { class: "person" }, avatar(s.from.avatar),
      el("span", { class: "name" }, el("a", { href: at("files", s.path) }, s.path), el("span", { class: "sub soft small" }, s.from.name + " · " + rights(s.perms))),
      dots(s.path, () => [item(T("Leave the folder…"), () => leaveDialog(s), "red")]))),
    ...info.links.filter(l => l.incoming).map(l => el("li", { class: "person" }, avatar(l.from.avatar),
      el("span", { class: "name" }, el("a", { href: "#/from/" + l.token }, names(l)), el("span", { class: "sub soft small" }, T("{} · {} · only in the browser", l.from.name, rights(l.perms)))),
      dots(names(l), () => [item(T("Leave"), async () => { await api("unlink", null, { id: l.id }); await render(); }, "red")])))];
  return [
    pathLine("", T("Shares")),
    el("section", {}, el("h2", {}, T("With other users")), people.length ? el("ul", { class: "card rows" }, people) : el("p", { class: "soft" }, T("You do not share any files with anyone."))),
    el("section", {}, el("h2", {}, T("Public links")), open.length ? el("ul", { class: "card rows" }, open) : el("p", { class: "soft" }, T("You have no public links."))),
    el("section", {}, el("h2", {}, T("Shared with me")), given.length ? el("ul", { class: "card rows" }, given) : el("p", { class: "soft" }, T("Nobody has shared anything with you yet."))),
  ];
}
