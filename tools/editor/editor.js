// Edytor panelu: CodeMirror 6 i markdown-it w jednym pliku. Buduje go build.sh; wynik leży w src/server/panel.
import { EditorState, Compartment, EditorSelection } from "@codemirror/state";
import { EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, highlightSpecialChars, drawSelection, dropCursor, rectangularSelection, crosshairCursor } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab, undo, redo } from "@codemirror/commands";
import { searchKeymap, highlightSelectionMatches, openSearchPanel, search } from "@codemirror/search";
import { completeAnyWord, autocompletion, completionKeymap, closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
import { bracketMatching, foldGutter, foldKeymap, indentOnInput, indentUnit, syntaxHighlighting, HighlightStyle, LanguageDescription, LanguageSupport, StreamLanguage } from "@codemirror/language";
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
  { tag: [t.standard(t.variableName), t.standard(t.name), t.labelName, t.namespace, t.macroName, t.annotation], color: "var(--c-name)" },
  { tag: [t.definition(t.variableName), t.definition(t.function(t.variableName)), t.definition(t.typeName)], color: "var(--stem)", fontWeight: "700" },
  { tag: [t.special(t.variableName), t.self, t.escape, t.special(t.brace)], color: "var(--c-link)" },
  { tag: [t.operator, t.bracket, t.punctuation, t.separator, t.derefOperator], color: "var(--soft)" },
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

/** Opis prostego języka: komentarze, napisy, liczby i słowa kluczowe. */
function simple({ comment, block, words, builtin, word, strings, number = /^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?/i, first, extra, caseless = true, lineComment }) {
  const set = s => new Set(s.split(" ")), key = set(words), known = set(builtin || "");
  function token(s, st) {
    if (st.inside) {
      const end = st.inside;
      if (end === '"') { for (let c; (c = s.next());) { if (c === "\\" && strings !== "raw") s.next(); else if (c === '"') { st.inside = null; break; } } return "string"; }
      if (s.skipTo(end)) { s.pos += end.length; st.inside = null; } else s.skipToEnd();
      return "comment";
    }
    if (s.sol()) { st.define = false; const t = first?.(s); if (t) return t; }
    if (s.eatSpace()) return null;
    if (block && s.match(block[0])) { st.inside = block[1]; return token(s, st) || "comment"; }
    if (s.match(comment)) { s.skipToEnd(); return "comment"; }
    const t = extra?.(s, st);
    if (t) return t;
    if (s.peek() === '"') { s.next(); st.inside = '"'; const r = s.eol() ? "string" : token(s, st); if (strings === "raw") st.inside = null; return r; }
    if (s.match(number) && !(s.peek() && /[\w:]/.test(s.peek()))) return "number";
    const m = s.match(word);
    if (!m) { s.next(); return /[()[\]{}]/.test(s.current()) ? "bracket" : null; }
    const w = caseless ? m[0].toLowerCase() : m[0];
    if (st.define) { st.define = false; return "def"; }
    if (/^defun(-q)?$/.test(w)) st.define = true;
    return key.has(w) ? "keyword" : known.has(w) || /^(vla|vlax|vlr|vl)-/.test(w) ? "builtin" : null;
  }
  return StreamLanguage.define({
    token,
    startState: () => ({ inside: null, define: false }),
    languageData: { commentTokens: { line: lineComment, block: block && { open: block[0], close: block[1] } } },
  });
}
const autolisp = () => simple({
  block: [";|", "|;"], comment: /^;/, lineComment: ";", word: /^[^\s()'"`;,]+/,
  words: "defun defun-q lambda setq set quote function if cond while repeat foreach progn and or not t nil pi *error* princ command command-s vl-cmdf load exit quit",
  builtin: "abs acad_colordlg action_tile alert alloc angle angtof angtos append apply arx arxload ascii assoc atan atof atoi atom atoms-family autoarxload autoload bitwise boole boundp caddr cadr caar cdar cddr cadddr car cdr chr client_data_tile close cons cos cvunit dictadd dictnext dictremove dictrename dictsearch dimx_tile dimy_tile distance distof done_dialog end_image end_list entdel entget entlast entmake entmakex entmod entnext entsel entupd eq equal eval exp expt fill_image findfile fix float gc gcd get_attr get_tile getangle getcfg getcname getcorner getdist getenv getfiled getint getkword getorient getpoint getreal getstring getvar graphscr grclear grdraw grread grtext grvecs handent help initget inters itoa last length list listp load_dialog log logand logior lsh mapcar max mem member menucmd min minusp mode_tile namedobjdict nentsel nentselp new_dialog nth null numberp open osnap polar prin1 print prompt read read-char read-line redraw regapp rem reverse rtos set_tile setcfg setenv setvar sin slide_image snvalid sqrt ssadd ssdel ssget ssgetfirst sslength ssmemb ssname ssnamex sssetfirst start_dialog start_image start_list startapp strcase strcat strlen subst substr tablet tblnext tblobjname tblsearch terpri textbox textpage textscr trace trans type unload_dialog untrace vector_image ver vports wcmatch write-char write-line xdroom xdsize xload zerop",
  extra: s => s.eat("'") || s.eat("`") ? "atom" : null,
});
const batch = () => simple({
  comment: /^(@?rem\b|::)/i, lineComment: "REM ", word: /^[\w.$-]+/, strings: "raw",
  words: "if else exist not defined errorlevel for in do goto call exit setlocal endlocal shift pause equ neq lss leq gtr geq",
  builtin: "echo set cd chdir md mkdir rd rmdir del erase copy xcopy robocopy move ren rename type start title color cls dir pushd popd attrib find findstr sort tasklist taskkill reg net sc ping ipconfig powershell cmd assoc ftype ver vol date time where timeout choice off on",
  first: s => s.match(/^\s*:[^:\s]\S*/) ? "labelName" : null,
  extra: s => s.match(/^%(~?[\w~]*\d|\*|%~?\w+|[^%\s]+%)/) || s.match(/^![^!\s]+!/) ? "variableName.special" : s.match(/^\/[\w?]+/) ? "attributeName" : null,
});
const log = () => simple({
  comment: /^(#|\/\/)/, word: /^[\p{L}\p{N}_-]+/u, words: "error fatal panic critical exception failed failure err błąd", builtin: "warn warning notice ostrzeżenie", number: /^\d+([.:,/-]\d+)*/,
  first: s => s.match(/^\[?\d{4}-\d\d-\d\d[T ]?[\d:.,]*(Z|[+-]\d\d:?\d\d)?\]?/) ? "meta" : null, extra: s => s.match(/^\b(info|debug|trace)\b/i) ? "atom" : null,
});
const own = (name, make) => LanguageDescription.of({ name, load: async () => new LanguageSupport(make()) });
/** Wszystkie języki; własne na początku, bo o nie pyta się najczęściej. */
const all = [own("AutoLISP", autolisp), own("Batch (cmd)", batch), own("Dziennik (log)", log), ...languages];

// Rozszerzenia, których nie zna lista CodeMirror, i pliki rozpoznawane po całej nazwie.
const byEnding = {
  AutoLISP: "lsp mnl", C: "dcl ino pde", "Batch (cmd)": "bat cmd btm nt", "Dziennik (log)": "log out trace", "C++": "inl ipp tpp glsl hlsl vert frag comp metal cu", "C#": "csx cake", PowerShell: "ps1xml pssc psrc",
  Shell: "zsh fish ash dash command profile envrc ebuild install", "Common Lisp": "lsp.txt asd emacs", Scheme: "rkt sld", Python: "pyi pyx pxd pyt wsgi gyp gypi sage", Rust: "ron",
  XML: "xaml csproj vbproj fsproj vcxproj filters props targets config resx settings manifest plist kml gpx xslt wsdl xsd rss atom opf ncx rels drawio fodt fods fb2 xul qrc ui tmx dae x3d mxl musicxml nuspec wxs cui rng sch",
  JSON: "geojson topojson webmanifest har ipynb jsonc json5 jsonl ndjson avsc code-workspace excalidraw gltf arb", YAML: "yml.dist clang-format cff sls",
  "Properties files": "cfg conf cnf inf reg env editorconfig gitconfig gitmodules desktop service socket timer mount url lng lang prefs theme iss isl arg dsp prj htaccess npmrc yarnrc pylintrc flake8 repo", TOML: "lock",
  "VB.NET": "bas cls frm vba", VBScript: "vbs wsf", SQL: "ddl dml", LaTeX: "sty bib bbx cbx dtx ins", JavaScript: "mjs cjs es6 jsm gs", TypeScript: "mts cts", HTML: "xhtml shtml hta ejs hbs mustache njk", Groovy: "gradle jenkinsfile", Ruby: "gemspec rake podspec ru",
  diff: "patch rej", Pascal: "dpr dpk lpr pp", Perl: "t cgi", Nginx: "nginx", Tcl: "tk", "Web IDL": "webidl", ProtoBuf: "protodevel", Go: "mod work", Troff: "1 man", PHP: "phtml php5 inc", Lua: "rockspec nse", Octave: "matlab", Dockerfile: "dockerfile containerfile",
};
const endings = new Map(Object.entries(byEnding).flatMap(([name, list]) => list.split(" ").map(e => [e, name])));
const byName = [[/^(Dockerfile|Containerfile)(\..+)?$/i, "Dockerfile"], [/^\.?(bash(rc|_profile|_aliases|_history)|zshrc|zprofile|profile|kshrc)$/i, "Shell"], [/^(Makefile|GNUmakefile|Kbuild)$/i, "Shell"], [/^(Jenkinsfile)$/i, "Groovy"], [/^(Gemfile|Rakefile|Vagrantfile|Podfile|Brewfile)$/i, "Ruby"], [/^\.(env|gitignore|dockerignore|gitattributes)(\..+)?$/i, "Properties files"], [/^(nginx\.conf)$/i, "Nginx"], [/^(crontab|fstab|hosts|sshd?_config)$/i, "Properties files"], [/^\.?(emacs)$/i, "Common Lisp"], [/^acad\w*\.(lsp|mnl)$/i, "AutoLISP"]];
const shebang = [[/python/, "Python"], [/\b(ba|z|k|da|a)?sh\b/, "Shell"], [/pwsh|powershell/, "PowerShell"], [/node|deno|bun/, "JavaScript"], [/perl/, "Perl"], [/ruby/, "Ruby"], [/php/, "PHP"], [/lua/, "Lua"], [/sbcl|clisp|emacs/, "Common Lisp"], [/guile|racket/, "Scheme"], [/Rscript/, "R"], [/tclsh|wish/, "Tcl"], [/groovy/, "Groovy"], [/rust-script|cargo/, "Rust"]];

/** Rodzaj pliku po nazwie, a gdy ona nic nie mówi, po treści. Pusty napis to zwykły tekst. */
function guess(name, text) {
  if (isMarkdown(name)) return "Markdown";
  const known = byName.find(x => x[0].test(name))?.[1] || endings.get(name.toLowerCase().split(".").at(-1)) || LanguageDescription.matchFilename(languages, name)?.name;
  if (known) return known;
  const top = text.slice(0, 4000), line = top.split("\n", 1)[0];
  if (line.startsWith("#!")) return shebang.find(x => x[0].test(line))?.[1] || "";
  if (/^\s*<\?xml|^\s*<(svg|project|configuration)\b/i.test(top)) return "XML";
  if (/^\s*<(!doctype html|html)\b/i.test(top)) return "HTML";
  if (/^\s*<\?php/.test(top)) return "PHP";
  if (/^\s*[[{]/.test(top) && /["\]}]\s*[:,\]}]/.test(top)) { try { JSON.parse(text); return "JSON"; } catch { /* to nie JSON */ } }
  if (/^(diff --git|--- .+\n\+\+\+ |Index: )/m.test(top)) return "diff";
  if (/^\s*(;.*\n|\s)*\((defun|setq|vl-load-com|princ|command)\b/i.test(top)) return /\(defun\s+c:|\bvl(ax?|r)?-|\((ssget|entget|getvar|princ\))/i.test(text) ? "AutoLISP" : "Common Lisp";
  if (/^\s*(@echo off|rem |setlocal)/im.test(top)) return "Batch (cmd)";
  if (/^\s*(param\s*\(|\[CmdletBinding|#requires|function \w+-\w+|\$\w+\s*=.*\b[A-Z]\w+-[A-Z]\w+)/im.test(top)) return "PowerShell";
  if (/^(use \w+(::\w+)|(pub )?(fn|struct|enum|mod) \w+|#!?\[\w+)/m.test(top)) return "Rust";
  if (/^(from [\w.]+ import |import \w+(\.\w+)*( as \w+)?\s*$|def \w+\(.*\).*:\s*$)/m.test(top)) return "Python";
  if (/^\s*(select .+ from|create (table|view|database)|insert into)\b/im.test(top)) return "SQL";
  if (/^\[[^\]\n]+\]\s*$/m.test(top) && /^[\w. -]+\s*=/m.test(top)) return "Properties files";
  if (/^\[?\d{4}-\d\d-\d\d[T ]\d\d:\d\d/m.test(top)) return "Dziennik (log)";
  return "";
}

/** Wcięcie używane w pliku, żeby nowe wiersze do niego pasowały. */
function indentOf(text) {
  const n = {};
  let last = 0;
  for (const l of text.slice(0, 40000).split("\n")) {
    if (!l.trim()) continue;
    if (l[0] === "\t") { n.tab = (n.tab || 0) + 1; continue; }
    const w = l.search(/\S/), d = Math.abs(w - last);
    if (d > 1 && d < 9) n[d] = (n[d] || 0) + 1;
    last = w;
  }
  const best = Object.entries(n).sort((a, b) => b[1] - a[1])[0]?.[0];
  return !best ? "  " : best === "tab" ? "\t" : " ".repeat(best);
}

const isMarkdown = name => /\.(md|markdown|mdown|mkd)$/i.test(name);

/** Zakłada edytor w `host`. Własny korzeń cienia, bo tylko tam styl może wejść bez „unsafe-inline”. */
function open(host, { text, name, language, wrap = true, readOnly, changed, moved, save }) {
  const root = host.attachShadow({ mode: "open" }), box = document.createElement("div");
  root.append(box);
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(":host{display:block;min-height:0;min-width:0} div:first-child{height:100%}");
  root.adoptedStyleSheets = [sheet];
  const md = isMarkdown(name), lang = new Compartment(), lines = new Compartment();
  const keys = md ? [{ key: "Mod-b", run: commands.bold }, { key: "Mod-i", run: commands.italic }, { key: "Mod-k", run: commands.link }] : [];
  const view = new EditorView({
    parent: box, root,
    state: EditorState.create({
      doc: text,
      extensions: [
        lineNumbers(), highlightActiveLineGutter(), highlightSpecialChars(), history(), foldGutter(), drawSelection(), dropCursor(),
        EditorState.allowMultipleSelections.of(true), indentOnInput(), bracketMatching(), closeBrackets(), autocompletion(), EditorState.languageData.of(() => [{ autocomplete: completeAnyWord }]), rectangularSelection(), crosshairCursor(),
        highlightActiveLine(), highlightSelectionMatches(), search({ top: true }), syntaxHighlighting(colors), look, polish, lines.of(wrap ? EditorView.lineWrapping : []), indentUnit.of(indentOf(text)),
        keymap.of([{ key: "Mod-s", preventDefault: true, run: () => { save?.(); return true; } }, ...keys, ...closeBracketsKeymap, ...defaultKeymap, ...searchKeymap, ...historyKeymap, ...foldKeymap, ...completionKeymap, indentWithTab]),
        lang.of([]),
        EditorState.readOnly.of(!!readOnly), readOnly ? EditorView.contentAttributes.of({ inputmode: "none" }) : [],
        EditorView.contentAttributes.of({ "aria-label": "Treść pliku " + name, spellcheck: md ? "true" : "false" }),
        EditorView.updateListener.of(u => { if (u.docChanged) changed?.(); if (u.docChanged || u.selectionSet) tell(); }),
      ],
    }),
  });
  function tell() {
    const s = view.state, r = s.selection.main, l = s.doc.lineAt(r.head);
    moved?.(l.number, r.head - l.from + 1, s.selection.ranges.reduce((a, x) => a + x.to - x.from, 0));
  }
  let turn = 0;
  async function setLanguage(n) {
    const mine = ++turn;
    let l = [];
    if (n === "Markdown") l = markdown({ base: markdownLanguage, codeLanguages: all });
    else if (n) l = await all.find(x => x.name === n)?.load().catch(() => []) || [];
    if (mine === turn) view.dispatch({ effects: lang.reconfigure(l) });
  }
  setLanguage(language ?? guess(name, text));
  setTimeout(tell);
  return {
    // Końce wierszy zostają takie, jakie były w pliku.
    text: crlf => view.state.sliceDoc().replace(/\r?\n/g, crlf ? "\r\n" : "\n"),
    setLanguage, wrap: on => view.dispatch({ effects: lines.reconfigure(on ? EditorView.lineWrapping : []) }),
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

window.Edytor = { open, preview, isMarkdown, guess, languages: all.map(l => l.name).sort((a, b) => a.localeCompare(b, "pl")) };
