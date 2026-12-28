"use strict";
// Searching: names right away, and file content just after them, because it takes longer.

async function searchPage(q) {
  const [row, text] = input(T("What are you looking for?"), { type: "search", value: q, minlength: 2, maxlength: 200, required: true, autocomplete: "off", spellcheck: "false", enterkeyhint: "search" });
  const box = el("form", { class: "search", role: "search", onsubmit: e => { e.preventDefault(); go("#/search/" + encodeURIComponent(text.value.trim())); } }, row, el("button", { type: "submit" }, T("Search")));
  const names = el("section"), texts = el("section", { "aria-live": "polite" });
  const out = [pathLine("", T("Search")), box, names, texts];
  out.ready = () => { if (!q) text.focus(); };
  if (!q) {
    names.append(el("p", { class: "soft" }, T("Searches the names of files and folders and the content of text files such as Markdown, TXT, CSV or code. Accents and letter case do not matter.")));
    return out;
  }
  const show = (box, title, r, none, note) => box.replaceChildren(el("h2", {}, title), r.items.length ? el("ul", { class: "tree" }, r.items.map(found)) : el("p", { class: "soft" }, none), r.more ? el("p", { class: "soft small" }, note) : "");
  show(names, T("Names"), await api("search", { q }), T("No name matches."), T("These are not all the results. Type something more precise."));
  texts.replaceChildren(el("h2", {}, T("In file content")), el("p", { class: "soft" }, T("Looking through the files…")));
  api("search", { q, inside: 1 }).then(
    r => show(texts, T("In file content"), r, r.more ? T("The files checked so far do not contain this text.") : T("No text file contains this text."), T("Not all files were checked, or there are more results. Type something more precise.")),
    e => { if (e.message) texts.replaceChildren(el("h2", {}, T("In file content")), el("p", { class: "error" }, e.message)); });
  return out;
}

/** A result looks and works like a row of the file list, and below the name it tells where it is and what was found. */
function found(f) {
  f.name = base(f.path);
  const li = el("li", {}, row(f, el("span", { class: "arrow" })));
  li.querySelector(".name span").append(el("span", { class: "sub soft small" }, parent(f.path) || T("Files")),
    f.hit ? el("span", { class: "sub small quote" }, el("span", { class: "soft" }, f.line + ": "), f.hit[0], el("mark", {}, f.hit[1]), f.hit[2]) : "");
  return li;
}
