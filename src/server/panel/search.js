"use strict";
// Wyszukiwanie: nazwy od razu, a treść plików zaraz po nich, bo trwa dłużej.

async function searchPage(q) {
  const [row, text] = input("Czego szukasz?", { type: "search", value: q, minlength: 2, maxlength: 200, required: true, autocomplete: "off", spellcheck: "false", enterkeyhint: "search" });
  const box = el("form", { class: "search", role: "search", onsubmit: e => { e.preventDefault(); go("#/szukaj/" + encodeURIComponent(text.value.trim())); } }, row, el("button", { type: "submit" }, "Szukaj"));
  const names = el("section"), texts = el("section", { "aria-live": "polite" });
  const out = [pathLine("", "Szukaj"), box, names, texts];
  out.ready = () => { if (!q) text.focus(); };
  if (!q) {
    names.append(el("p", { class: "soft" }, "Szuka w nazwach plików i folderów oraz w treści plików tekstowych, takich jak Markdown, TXT, CSV czy kod. Polskie znaki i wielkość liter nie mają znaczenia."));
    return out;
  }
  const show = (box, title, r, none, note) => box.replaceChildren(el("h2", {}, title), r.items.length ? el("ul", { class: "tree" }, r.items.map(found)) : el("p", { class: "soft" }, none), r.more ? el("p", { class: "soft small" }, note) : "");
  show(names, "Nazwy", await api("search", { q }), "Żadna nazwa nie pasuje.", "To nie wszystkie wyniki. Wpisz coś dokładniejszego.");
  texts.replaceChildren(el("h2", {}, "W treści plików"), el("p", { class: "soft" }, "Przeglądam pliki…"));
  api("search", { q, inside: 1 }).then(
    r => show(texts, "W treści plików", r, r.more ? "W sprawdzonej części plików nie ma tego tekstu." : "Żaden plik tekstowy nie zawiera tego tekstu.", "Nie wszystkie pliki zostały sprawdzone albo wyników jest więcej. Wpisz coś dokładniejszego."),
    e => { if (e.message) texts.replaceChildren(el("h2", {}, "W treści plików"), el("p", { class: "error" }, e.message)); });
  return out;
}

/** Wynik wygląda i działa jak wiersz listy plików, a pod nazwą mówi, gdzie leży i co znaleziono. */
function found(f) {
  f.name = base(f.path);
  const li = el("li", {}, row(f, el("span", { class: "arrow" })));
  li.querySelector(".name span").append(el("span", { class: "sub soft small" }, parent(f.path) || "Pliki"),
    f.hit ? el("span", { class: "sub small quote" }, el("span", { class: "soft" }, f.line + ": "), f.hit[0], el("mark", {}, f.hit[1]), f.hit[2]) : "");
  return li;
}
