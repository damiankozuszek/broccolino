"use strict";
// Udostępnianie: osobie z tego serwera albo każdemu, kto dostanie link.

/** Link publiczny albo udostępnienie widoczne tylko w panelu, które obejmuje dokładnie te pozycje. */
const linksOf = items => scope.token ? [] : info.links.filter(l => !l.incoming && l.items.length === items.length && items.every(f => l.items.some(i => i.path === f.path)));

/** Kto jeszcze widzi ten plik lub folder. */
function shareText(path) {
  if (scope.token) return null;
  const s = info.shares.find(s => inShare(path, s)), out = [];
  if (s && !s.mine) out.push("Udostępnia: " + s.from.name + " · " + rights(s.perms) + ". Nie zajmuje Twojego miejsca.");
  const who = s ? s.guests.map(g => g.name + " (" + rights(g.perms) + ")") : [];
  for (const l of info.links.filter(l => !l.incoming && !l.dead && l.items.some(i => i.path && inShare(path, i)))) who.push((l.guest ? l.guest.name : "link publiczny") + " (" + rights(l.perms) + ")");
  if (who.length) out.push("Udostępniasz: " + who.join(", ") + ".");
  return out.join(" ") || null;
}
const shareLine = path => path && shareText(path) && el("p", { class: "soft small" }, shareText(path));

/** Pole wyszukujące osobę po kilku literach imienia albo po całym adresie. */
function personField(known) {
  const [row, text] = input("Imię albo cały e-mail osoby", { type: "search", autocomplete: "off", spellcheck: "false", value: known?.name });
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
  if (known) choose(known);
  return [el("div", {}, row, list), get];
}

/** Kopiuje tekst, na który trzeba jeszcze poczekać. Safari pozwala na to tylko od razu po kliknięciu. */
async function copy(promise, done, box = dialog.querySelector(".address")) {
  const wait = Promise.resolve(promise);
  try {
    if (navigator.clipboard && window.ClipboardItem) {
      const blob = wait.then(t => new Blob([t], { type: "text/plain" }));
      blob.catch(() => {}); // ten sam błąd zgłosi niżej `await wait`
      await navigator.clipboard.write([new ClipboardItem({ "text/plain": blob })]);
      return toast(done);
    }
  } catch { /* spróbujemy starszym sposobem */ }
  const text = await wait;
  try {
    if (navigator.clipboard) { await navigator.clipboard.writeText(text); return toast(done); }
  } catch { /* jak wyżej */ }
  if (box) { box.value = text.replaceAll("\n", " "); box.select(); } // w oknie ma być dokładnie to, co miało się skopiować
  // Bez HTTPS przeglądarka nie udostępnia nowszego sposobu kopiowania.
  toast(box && !text.includes("\n") && document.execCommand("copy") ? done : "Przeglądarka nie pozwala kopiować. Zaznacz i skopiuj adres z okna.");
}

/** Adresy linku: strona z plikami, sam obraz albo samo pobieranie. */
const linkUrl = l => location.origin + "/s/" + l.token;
const directUrl = (l, what, name) => linkUrl(l) + "/" + what + "/" + encodeURIComponent(name);

const DAY = 86400;
const untilText = l => l.dead ? "wygasł " + date(l.until) : l.until ? "do " + date(l.until) : "bez terminu";

/** Okno udostępniania. `edit`: istniejące udostępnienie, które zmieniamy. */
async function shareDialog(items, edit) {
  if (!scope.token) await loadInfo();
  const dirs = items.some(f => f.dir), single = items.length === 1 && items[0], images = items.filter(f => !f.dir && imageName(f.name));
  const limit = items.reduce((a, f) => a & allowed(f.path), ALL);
  const again = async () => { await render(); await shareDialog(items); };
  let perms = edit ? edit.perms : VIEW | DOWNLOAD & limit;
  let saved = edit?.token && !edit.guest ? edit : null;

  // Komu?
  const kind = (value, label, hint) => {
    const i = el("input", { type: "radio", name: "kind", value, checked: (value === "link") === !!(edit?.token && !edit.guest), onchange: () => adjust() });
    return [el("label", { class: "choice" }, i, el("span", {}, label, el("span", { class: "sub soft small" }, hint))), i];
  };
  const [userRow] = kind("user", "Inny użytkownik", "osoba, która ma konto na tym serwerze");
  const [linkRow, linkRadio] = kind("link", "Link publiczny", "każdy, komu przekażesz adres");
  const [personRow, person] = personField(edit?.guest || (edit && !edit.token ? edit : null));

  // Na co pozwalasz?
  const box = (bit, label) => {
    const i = el("input", { type: "checkbox", disabled: !(limit & bit), onchange: () => { toggle(bit, i.checked); adjust(); } });
    return { bit, i, row: el("label", { class: "choice" }, i, el("span", {}, label)) };
  };
  const boxes = [box(VIEW, "Może wyświetlać"), box(DOWNLOAD, "Może pobierać"), box(EDIT, "Może edytować"), box(SHARE, "Może udostępniać"), dirs && box(UPLOAD, "Może wysyłać")].filter(Boolean);
  function toggle(bit, on) {
    perms = on ? perms | bit : perms & ~bit;
    // Pobieranie i edycja bez podglądu nie mają sensu, a edycja obejmuje też nowe pliki.
    if (on && bit & (DOWNLOAD | EDIT)) perms |= VIEW;
    if (on && bit === EDIT) perms |= UPLOAD;
    if (!on && bit === VIEW) perms &= ~(DOWNLOAD | EDIT);
    if (!on && bit === UPLOAD) perms &= ~EDIT;
  }
  const note = el("p", { class: "soft small" });

  // Link publiczny.
  const address = el("input", { class: "address", readonly: true, "aria-label": "Adres linku", onfocus: e => e.target.select() });
  const [passRow, pass] = input("Hasło do linku" + (saved?.password ? " (puste: bez zmiany)" : " (nieobowiązkowe)"), { type: "text", autocomplete: "off", maxlength: 200 });
  // Pole pokazuje pełne dni do końca; nietknięte zostawia dokładny termin istniejącego linku.
  const left = saved ? saved.until ? String(Math.max(0, Math.ceil((saved.until - Date.now() / 1000) / DAY))) : "" : "90";
  const [untilRow, until] = input(saved ? "Pozostało dni (puste: bez terminu)" : "Ile dni działa (puste: bez terminu)", { inputmode: "numeric", autocomplete: "off", maxlength: 5, value: left });
  const noPass = saved?.password && el("label", { class: "choice" }, el("input", { type: "checkbox" }), el("span", {}, "Usuń dotychczasowe hasło"));
  let last = null;
  async function save() {
    const now = JSON.stringify([perms, pass.value, until.value, noPass && noPass.firstChild.checked]);
    if (saved && last === now) return saved;
    const days = until.value.trim();
    if (days && !/^[1-9]\d*$/.test(days) && !(saved && days === left)) throw new Error("Liczba dni musi być większa od zera. Puste pole oznacza brak terminu.");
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
  const page = () => copyLink(linkUrl, "Skopiowano link.");
  const openCopy = () => copyLink(l => images.map(f => directUrl(l, "open", f.name)).join("\n"), images.length > 1 ? "Skopiowano adresy obrazów." : "Skopiowano adres obrazu.");
  const getCopy = () => copyLink(l => directUrl(l, "get", single ? single.dir ? single.name + ".zip" : single.name : "Broccolino.zip"), "Skopiowano link do pobrania.");
  const keep = async () => {
    err.textContent = "";
    try { await save(); } catch (e) { err.textContent = e.message; return; }
    toast("Zapisano zmiany linku.");
    dialog.close();
    await render();
  };
  const forLink = el("div", {}, address, err,
    untilRow, passRow, noPass,
    el("div", { class: "foot" }, closeButton(), edit && action("Zapisz", "quiet", keep), el("span", { class: "split" }, action("Kopiuj link", "", page),
      el("button", { type: "button", "aria-haspopup": "menu", "aria-expanded": "false", "aria-label": "Inne rodzaje linku", onclick: e => openMenu(e.currentTarget, [
        !!(perms & VIEW) && item("Kopiuj link do podglądu", page),
        !!(perms & VIEW) && images.length > 0 && item("Kopiuj link do otwarcia w przeglądarce", openCopy),
        !!(perms & DOWNLOAD) && item("Kopiuj link do pobrania", getCopy),
        !(perms & VIEW) && item("Kopiuj link do wysyłania plików", page),
      ]) }, icon("arrow")))));

  // Inna osoba.
  const forUser = form("Wyślij", async () => {
    const who = await person();
    await api("share", null, { paths: items.map(f => f.path), link: scope.token, user: who.id, perms: dirs ? perms : perms & ~UPLOAD });
    toast((single ? "„" + single.name + "”" : "Zaznaczone pozycje") + " – udostępniono: " + who.name + ".");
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
    note.textContent = drop ? "Sama możliwość wysyłania: ta osoba doda pliki do folderu, ale nie zobaczy, co w nim jest."
      : only ? "Bez pobierania pliki widać tylko w przeglądarce. To, co widać na ekranie, da się jednak zawsze skopiować, choćby zdjęciem ekranu."
        : pub ? "" : dirs && !scope.token ? "Folder pojawi się u tej osoby obok jej własnych, także na komputerze. Miejsce zajmuje tylko u Ciebie." : "Ta osoba znajdzie to w swoim panelu, pod listą plików.";
  }
  adjust();

  // Kto ma już dostęp.
  const have = scope.token || edit ? [] : [
    ...(single && single.dir ? info.shares.filter(s => s.path === single.path).flatMap(s => s.guests.map(g => ({ ...g, share: s.id }))) : []),
    ...linksOf(items)];
  openDialog((edit ? "Zmień udostępnianie: " : "Udostępnij: ") + (single ? single.name : plural(items.length, "pozycja", "pozycje", "pozycji")),
    have.length > 0 && el("ul", { class: "rows" }, have.map(h => accessRow(h, items, again))),
    el("fieldset", {}, el("legend", {}, "Komu?"), userRow, personRow, linkRow),
    el("fieldset", {}, el("legend", {}, "Uprawnienia"), boxes.map(b => b.row), note),
    forUser, forLink);
}

/** Jedna osoba albo link z listy tych, którzy mają dostęp. */
function accessRow(h, items, again, title) {
  const who = h.token ? h.guest?.name || "Link publiczny" : h.name;
  const more = [rights(h.perms), h.token && !h.guest && untilText(h), h.password && "z hasłem"].filter(Boolean).join(" · ");
  return el("li", { class: "person" }, h.token && !h.guest ? el("span", { class: "avatar globe", "aria-hidden": "true" }, "://") : avatar((h.guest || h).avatar),
    el("span", { class: "name" }, title || who, el("span", { class: "sub soft small" }, (title && !(h.token && !h.guest) ? who + " · " : "") + more)),
    dots(who, () => [
      h.token && !h.guest && item("Kopiuj link", () => copy(linkUrl(h), "Skopiowano link.")),
      h.token && !h.guest && item("Otwórz", linkUrl(h)),
      !h.from && item("Zmień…", () => shareDialog(items, h)),
      item(h.token && !h.guest ? "Usuń link" : "Odbierz dostęp", async () => {
        await (h.token ? api("unlink", null, { id: h.id }) : api("unshare", null, { id: h.share, user: h.id }));
        toast(h.token && !h.guest ? "Link już nie działa." : who + " nie ma już dostępu.");
        await again();
      }, "red"),
    ]));
}

/** Panel udostępnień: osobom, linkami publicznymi i to, co udostępniono mnie. */
async function sharedPage() {
  const names = l => l.items.map(i => i.name).slice(0, 3).join(", ") + (l.items.length > 3 ? " i " + (l.items.length - 3) + " więcej" : "") + (l.items.every(i => i.gone) ? " (już nie ma tych plików)" : "");
  const itemsOf = l => l.items.map(i => ({ ...i, path: i.path || i.name }));
  const people = [
    ...info.shares.flatMap(s => s.guests.map(g => accessRow({ ...g, share: s.id }, [{ path: s.path, name: base(s.path), dir: true }], render, s.path))),
    ...info.links.filter(l => !l.incoming && l.guest).map(l => accessRow(l, itemsOf(l), render, names(l)))];
  const open = info.links.filter(l => !l.incoming && !l.guest).map(l => accessRow(l, itemsOf(l), render, names(l)));
  const given = [
    ...info.shares.filter(s => !s.mine).map(s => el("li", { class: "person" }, avatar(s.from.avatar),
      el("span", { class: "name" }, el("a", { href: at("pliki", s.path) }, s.path), el("span", { class: "sub soft small" }, s.from.name + " · " + rights(s.perms))),
      dots(s.path, () => [item("Zrezygnuj z folderu…", () => leaveDialog(s), "red")]))),
    ...info.links.filter(l => l.incoming).map(l => el("li", { class: "person" }, avatar(l.from.avatar),
      el("span", { class: "name" }, el("a", { href: "#/od/" + l.token }, names(l)), el("span", { class: "sub soft small" }, l.from.name + " · " + rights(l.perms) + " · tylko w przeglądarce")),
      dots(names(l), () => [item("Zrezygnuj", async () => { await api("unlink", null, { id: l.id }); await render(); }, "red")])))];
  return [
    pathLine("", "Udostępnienia"),
    el("section", {}, el("h2", {}, "Innym użytkownikom"), people.length ? el("ul", { class: "card rows" }, people) : el("p", { class: "soft" }, "Nie udostępniasz nikomu żadnych plików.")),
    el("section", {}, el("h2", {}, "Linki publiczne"), open.length ? el("ul", { class: "card rows" }, open) : el("p", { class: "soft" }, "Nie masz żadnych linków publicznych.")),
    el("section", {}, el("h2", {}, "Udostępnione mnie"), given.length ? el("ul", { class: "card rows" }, given) : el("p", { class: "soft" }, "Nikt Ci jeszcze niczego nie udostępnił.")),
  ];
}
