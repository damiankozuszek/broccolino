// The language of the panel. The server puts LANG, LANGS, TEXTS and EDITOR before this file. Texts in the code are English and
// serve as keys; a text without a translation stays English.
document.documentElement.lang = LANG;
/** With the region from the browser, e.g. `en-GB`, because dates and numbers depend on it. */
const LOCALE = navigator.languages.find(l => l.split("-")[0] === LANG) || LANG;
const [THOUSANDS = " ", COMMA = "."] = ["group", "decimal"].map(t => new Intl.NumberFormat(LOCALE).formatToParts(1234567.5).find(p => p.type === t)?.value);
/** Puts `args` into `{}` in order, or into `{0}`, `{1}` where the translation needs another one. */
const T = (text, ...args) => {
  let n = 0;
  return args.length ? (TEXTS[text] ?? text).replace(/\{(\d*)\}/g, (_, i) => args[i || n++]) : TEXTS[text] ?? text;
};
/** The form for a number: `"{} file|{} files"`; Polish has three. */
const Tn = (text, n) => {
  const forms = (TEXTS[text] ?? text).split("|"), h = n % 100, few = h % 10 > 1 && h % 10 < 5 && (h < 12 || h > 14);
  return forms[n === 1 ? 0 : forms.length < 3 || few ? 1 : 2].replace("{}", n.toLocaleString(LOCALE));
};
/** The choice is kept in a cookie, because the server translates its answers too. */
function setLang(code) {
  document.cookie = `lang=${code}; Path=/; Max-Age=31536000; SameSite=Lax`;
  location.reload();
}
const langPicker = () => {
  const s = document.createElement("select");
  s.className = "langs";
  s.setAttribute("aria-label", "Language");
  s.append(...Object.entries(LANGS).map(([code, name]) => new Option(name, code, false, code === LANG)));
  s.addEventListener("change", () => setLang(s.value));
  return s;
};
