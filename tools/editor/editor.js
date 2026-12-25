// Edytor panelu: CodeMirror 6 i markdown-it w jednym pliku. Buduje go build.sh; wynik leży w src/server/panel.
import { EditorState, Compartment, EditorSelection } from "@codemirror/state";
import { EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, highlightSpecialChars, drawSelection, dropCursor, rectangularSelection, crosshairCursor } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab, undo, redo } from "@codemirror/commands";
import { searchKeymap, highlightSelectionMatches, openSearchPanel, search } from "@codemirror/search";
import { autocompletion, completionKeymap, closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
import { bracketMatching, foldGutter, foldKeymap, indentOnInput, indentUnit, syntaxHighlighting, HighlightStyle, LanguageDescription } from "@codemirror/language";
import { languages } from "@codemirror/language-data";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { tags as t } from "@lezer/highlight";
import MarkdownIt from "markdown-it";

const colors = HighlightStyle.define([
  { tag: [t.heading, t.strong], color: "var(--stem)", fontWeight: "700" },
  { tag: t.heading1, fontSize: "1.35em" },
  { tag: t.heading2, fontSize: "1.18em" },
  { tag: t.emphasis, fontStyle: "italic" },
  { tag: t.strikethrough, textDecoration: "line-through" },
  { tag: [t.link, t.url], color: "var(--c-link)", textDecoration: "underline" },
  { tag: [t.keyword, t.operatorKeyword, t.modifier], color: "var(--c-key)" },
  { tag: [t.string, t.special(t.string), t.regexp], color: "var(--c-text)" },
  { tag: [t.number, t.bool, t.null, t.atom], color: "var(--c-num)" },
  { tag: [t.function(t.variableName), t.function(t.propertyName), t.className, t.typeName, t.tagName], color: "var(--c-name)" },
  { tag: [t.propertyName, t.attributeName], color: "var(--stem)" },
  { tag: [t.comment, t.quote, t.meta], color: "var(--soft)", fontStyle: "italic" },
  { tag: [t.processingInstruction, t.monospace], color: "var(--c-text)" },
  { tag: t.invalid, color: "var(--red)" },
]);

const look = EditorView.theme({
  "&": { height: "100%", color: "var(--ink)", backgroundColor: "var(--card)", fontSize: "15px" },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": { fontFamily: "'JetBrains Mono', Consolas, monospace", lineHeight: "1.6", overflow: "auto" },
  ".cm-content": { caretColor: "var(--green)", paddingBlock: "12px" },
  ".cm-cursor": { borderLeftColor: "var(--green)", borderLeftWidth: "2px" },
  ".cm-gutters": { backgroundColor: "var(--card)", color: "var(--soft)", border: "none" },
  ".cm-activeLine, .cm-activeLineGutter": { backgroundColor: "color-mix(in srgb, var(--green) 7%, transparent)" },
  "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground": { background: "color-mix(in srgb, var(--green) 28%, transparent)" },
  ".cm-selectionMatch, .cm-searchMatch": { backgroundColor: "color-mix(in srgb, var(--c-num) 30%, transparent)" },
  ".cm-searchMatch-selected": { backgroundColor: "color-mix(in srgb, var(--c-num) 60%, transparent)" },
  ".cm-matchingBracket": { backgroundColor: "color-mix(in srgb, var(--green) 30%, transparent) !important" },
  ".cm-foldPlaceholder": { background: "var(--hover)", border: "1px solid var(--line)", color: "var(--soft)" },
  ".cm-panels": { backgroundColor: "var(--raised)", color: "var(--ink)", borderColor: "var(--line)" },
  ".cm-panels.cm-panels-top": { borderBottom: "1px solid var(--line)" },
  ".cm-search": { display: "flex", flexWrap: "wrap", alignItems: "center", gap: "6px", padding: "8px 34px 8px 10px !important" },
  ".cm-search br": { display: "none" },
  ".cm-search label": { display: "inline-flex", alignItems: "center", gap: "4px", fontSize: "13px" },
  ".cm-textfield": { font: "inherit", fontSize: "14px", minHeight: "32px", padding: "2px 8px", margin: "0 !important", border: "1px solid var(--soft)", borderRadius: "4px", background: "var(--bg)", color: "var(--ink)" },
  ".cm-button": { font: "inherit", fontSize: "13px", minHeight: "32px", margin: "0 !important", border: "1px solid var(--mid)", borderRadius: "4px", background: "none", color: "var(--green)", cursor: "pointer" },
  ".cm-search [name=close]": { fontSize: "22px", color: "var(--soft)", cursor: "pointer", right: "10px" },
  ".cm-tooltip": { backgroundColor: "var(--raised)", border: "1px solid var(--line)", color: "var(--ink)" },
  ".cm-tooltip-autocomplete ul li[aria-selected]": { background: "var(--hover)", color: "var(--stem)" },
});

const polish = EditorState.phrases.of({
  Find: "Znajdź", Replace: "Zamień na", next: "następne", previous: "poprzednie", all: "zaznacz wszystkie",
  "match case": "wielkość liter", regexp: "regex", "by word": "całe słowa", replace: "zamień", "replace all": "zamień wszystkie", close: "zamknij",
  "current match": "bieżące trafienie", "on line": "w wierszu", "replaced match on line $": "zamieniono w wierszu $", "replaced $ matches": "zamieniono: $",
  "Go to line": "Idź do wiersza", go: "idź", "Folded lines": "Zwinięte wiersze", "Unfolded lines": "Rozwinięte wiersze", to: "do", "folded code": "zwinięte", unfold: "rozwiń", "Fold line": "Zwiń", "Unfold line": "Rozwiń", "Control character": "Znak sterujący", "Selection deleted": "Usunięto zaznaczenie", Completions: "Podpowiedzi",
});

/** Otacza zaznaczenie znacznikami albo je zdejmuje. */
const wrap = mark => view => {
  view.dispatch(view.state.changeByRange(r => {
    const d = view.state.doc, n = mark.length, text = d.sliceString(r.from, r.to);
    if (d.sliceString(r.from - n, r.from) === mark && d.sliceString(r.to, r.to + n) === mark) {
      return { changes: [{ from: r.from - n, to: r.from }, { from: r.to, to: r.to + n }], range: EditorSelection.range(r.from - n, r.to - n) };
    }
    return { changes: { from: r.from, to: r.to, insert: mark + text + mark }, range: EditorSelection.range(r.from + n, r.to + n) };
  }), { userEvent: "input", scrollIntoView: true });
  return true;
};
/** Dodaje znacznik na początku każdego zaznaczonego wiersza albo go usuwa. */
const lines = (mark, any) => view => {
  const { doc, selection } = view.state, all = [];
  for (const r of selection.ranges) for (let n = doc.lineAt(r.from).number; n <= doc.lineAt(r.to).number; n++) all.push(doc.line(n));
  const has = all.every(l => l.text.startsWith(mark));
  view.dispatch({ changes: all.map((l, i) => {
    const old = l.text.match(any)?.[0].length || 0;
    return { from: l.from, to: l.from + old, insert: has ? "" : mark === "1. " ? i + 1 + ". " : mark };
  }), userEvent: "input" });
  return true;
};
const listMark = /^(- \[[ x]\] |[-*+] |\d+\. )/;
const insert = (text, from, to) => view => {
  const r = view.state.selection.main, chosen = view.state.sliceDoc(r.from, r.to);
  const out = text.replace("$", chosen || "tekst");
  view.dispatch({ changes: { from: r.from, to: r.to, insert: out }, selection: { anchor: r.from + out.indexOf(from), head: r.from + out.indexOf(from) + to }, userEvent: "input", scrollIntoView: true });
  return true;
};
const commands = {
  undo, redo, find: openSearchPanel, bold: wrap("**"), italic: wrap("*"), strike: wrap("~~"), code: wrap("`"),
  heading: view => {
    const l = view.state.doc.lineAt(view.state.selection.main.head), n = l.text.match(/^#* ?/)[0], level = n.trim().length;
    view.dispatch({ changes: { from: l.from, to: l.from + (level ? n.length : 0), insert: level >= 3 ? "" : "#".repeat(level + 1) + " " }, userEvent: "input" });
    return true;
  },
  list: lines("- ", listMark), numbers: lines("1. ", listMark), task: lines("- [ ] ", listMark), quote: lines("> ", /^> ?/),
  link: insert("[$](https://)", "https://", 8), table: insert("\n| Kolumna | Kolumna |\n| --- | --- |\n|  |  |\n", "Kolumna", 7),
};

const isMarkdown = name => /\.(md|markdown|mdown|mkd)$/i.test(name);

/** Zakłada edytor w `host`. Własny korzeń cienia, bo tylko tam styl może wejść bez „unsafe-inline”. */
function open(host, { text, name, readOnly, changed, save }) {
  const root = host.attachShadow({ mode: "open" }), box = document.createElement("div");
  root.append(box);
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(":host{display:block;min-height:0;min-width:0} div:first-child{height:100%}");
  root.adoptedStyleSheets = [sheet];
  const md = isMarkdown(name), lang = new Compartment(), lock = new Compartment();
  const crlf = text.includes("\r\n");
  const keys = md ? [{ key: "Mod-b", run: commands.bold }, { key: "Mod-i", run: commands.italic }, { key: "Mod-k", run: commands.link }] : [];
  const view = new EditorView({
    parent: box, root,
    state: EditorState.create({
      doc: text,
      extensions: [
        lineNumbers(), highlightActiveLineGutter(), highlightSpecialChars(), history(), foldGutter(), drawSelection(), dropCursor(),
        EditorState.allowMultipleSelections.of(true), indentOnInput(), bracketMatching(), closeBrackets(), autocompletion(), rectangularSelection(), crosshairCursor(),
        highlightActiveLine(), highlightSelectionMatches(), search({ top: true }), syntaxHighlighting(colors), look, polish, EditorView.lineWrapping, indentUnit.of("  "),
        keymap.of([{ key: "Mod-s", preventDefault: true, run: () => { save?.(); return true; } }, ...keys, ...closeBracketsKeymap, ...defaultKeymap, ...searchKeymap, ...historyKeymap, ...foldKeymap, ...completionKeymap, indentWithTab]),
        lang.of(md ? markdown({ base: markdownLanguage, codeLanguages: languages }) : []),
        lock.of([EditorState.readOnly.of(!!readOnly), EditorView.editable.of(!readOnly)]),
        EditorView.contentAttributes.of({ "aria-label": "Treść pliku " + name, spellcheck: md ? "true" : "false" }),
        EditorView.updateListener.of(u => { if (u.docChanged) changed?.(); }),
      ],
    }),
  });
  if (!md) LanguageDescription.matchFilename(languages, name)?.load().then(l => view.dispatch({ effects: lang.reconfigure(l) })).catch(() => {});
  return {
    // Końce wierszy zostają takie, jakie były w pliku.
    text: () => view.state.sliceDoc().replace(/\r?\n/g, crlf ? "\r\n" : "\n"),
    run: cmd => { commands[cmd](view); if (cmd !== "find") view.focus(); },
    focus: () => view.focus(),
    doc: () => view.state.doc,
    close: () => view.destroy(),
  };
}

const parser = new MarkdownIt({ html: false, linkify: true, breaks: false });
// Wyrównanie kolumn jako klasa: atrybutu style nie przepuszcza polityka bezpieczeństwa strony.
parser.core.ruler.push("align", ({ tokens }) => {
  for (const x of tokens) {
    const s = x.attrGet("style");
    if (s) x.attrs = [["class", "to-" + s.split(":")[1]]];
  }
});

/** Podgląd Markdown jako gotowe węzły. HTML z pliku zostaje zwykłym tekstem. `image` zamienia adres obrazu z pliku. */
function preview(text, image) {
  const body = new DOMParser().parseFromString(parser.render(text), "text/html").body;
  for (const a of body.querySelectorAll("a")) { a.target = "_blank"; a.rel = "noopener noreferrer"; }
  for (const i of body.querySelectorAll("img")) {
    const src = image(i.getAttribute("src"));
    if (src) { i.src = src; i.loading = "lazy"; continue; }
    // Obrazów z obcych stron nie pobieramy, żeby otwarcie pliku nikogo o tym nie powiadamiało.
    const a = document.createElement("a");
    a.href = i.src; a.target = "_blank"; a.rel = "noopener noreferrer"; a.textContent = i.alt || i.getAttribute("src");
    i.replaceWith(a);
  }
  for (const li of body.querySelectorAll("li")) {
    const first = li.firstChild?.nodeName === "P" ? li.firstChild.firstChild : li.firstChild;
    const m = first?.nodeType === 3 && first.data.match(/^\[([ xX])\] /);
    if (!m) continue;
    first.data = first.data.slice(4);
    const c = document.createElement("input");
    c.type = "checkbox"; c.disabled = true;
    if (m[1] !== " ") c.setAttribute("checked", "");
    first.before(c, " ");
    li.className = "task";
  }
  for (const tb of body.querySelectorAll("table")) { const d = document.createElement("div"); d.className = "wide-table"; tb.replaceWith(d); d.append(tb); }
  return [...body.childNodes].map(n => document.importNode(n, true));
}

window.Edytor = { open, preview, isMarkdown };
