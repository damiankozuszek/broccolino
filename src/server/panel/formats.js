"use strict";
// Rozpoznawanie zawartości plików: kodowanie tekstu, podgląd bajtów oraz to, co jest w środku archiwów i dokumentów.

// ---- kodowanie ----

/** Przeglądarka nie zna kodowania z czasów DOS-u, a polskie pliki .bat i .txt bywają w nim do dziś. */
const DOS = "ÇüéâäůćçłëŐőîŹÄĆÉĹĺôöĽľŚśÖÜŤťŁ×čáíóúĄąŽžĘę¬źČş«»░▒▓│┤ÁÂĚŞ╣║╗╝Żż┐└┴┬├─┼Ăă╚╔╩╦╠═╬¤đĐĎËďŇÍÎě┘┌█▄ŢŮ▀ÓßÔŃńňŠšŔÚŕŰýÝţ´­˝˛ˇ˘§÷¸°¨˙űŘř■ ";
const CHARSETS = [["utf-8", "UTF-8"], ["utf-8-bom", "UTF-8 ze znacznikiem BOM"], ["utf-16le", "UTF-16 LE"], ["utf-16be", "UTF-16 BE"], ["windows-1250", "Windows-1250 (polskie Windows)"], ["iso-8859-2", "ISO-8859-2"], ["cp852", "CP852 (DOS)"], ["windows-1252", "Windows-1252 (zachodnie)"], ["windows-1251", "Windows-1251 (cyrylica)"], ["koi8-r", "KOI8-R (cyrylica)"], ["shift_jis", "Shift JIS (japońskie)"], ["gb18030", "GB18030 (chińskie)"]];
/** W tych można tylko czytać: przeglądarka nie potrafi w nich zapisać. */
const READ_ONLY = ["shift_jis", "gb18030"];

const starts = (b, ...v) => v.every((x, i) => b[i] === x);
/** Znaki pojedynczych bajtów 128–255. */
const upper = cs => cs === "cp852" ? DOS : new TextDecoder(cs).decode(Uint8Array.from({ length: 128 }, (_, i) => i + 128));

function decodeAs(b, cs) {
  if (cs === "cp852") {
    const parts = [];
    for (let i = 0; i < b.length; i += 32768) parts.push(String.fromCharCode(...b.subarray(i, i + 32768)));
    return parts.join("").replace(/[\x80-\xff]/g, c => DOS[c.charCodeAt(0) - 128]);
  }
  return new TextDecoder(cs === "utf-8-bom" ? "utf-8" : cs).decode(b);
}

/** Zwraca bajty albo zgłasza znak, którego w tym kodowaniu nie ma. */
function encodeAs(text, cs) {
  if (cs === "utf-8") return new TextEncoder().encode(text);
  if (cs === "utf-8-bom") return new TextEncoder().encode("\ufeff" + text);
  if (cs.startsWith("utf-16")) {
    const b = new DataView(new ArrayBuffer(text.length * 2 + 2)), le = cs === "utf-16le";
    b.setUint16(0, 0xfeff, le);
    for (let i = 0; i < text.length; i++) b.setUint16(i * 2 + 2, text.charCodeAt(i), le);
    return new Uint8Array(b.buffer);
  }
  const map = new Map([...upper(cs)].map((c, i) => [c, i + 128])), out = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i), n = c < 128 ? c : map.get(text[i]);
    if (n === undefined) throw Object.assign(new Error("Znaku „" + String.fromCodePoint(text.codePointAt(i)) + "” z wiersza " + text.slice(0, i).split("\n").length + " nie da się zapisać w kodowaniu " + charsetName(cs) + "."), { charset: true });
    out[i] = n;
  }
  return out;
}
const charsetName = cs => CHARSETS.find(c => c[0] === cs)[1].split(" (")[0];

/** Zgaduje kodowanie. `null` oznacza, że to nie jest tekst. */
function guessCharset(b, partial) {
  if (starts(b, 0xef, 0xbb, 0xbf)) return "utf-8-bom";
  if (starts(b, 0xff, 0xfe)) return "utf-16le";
  if (starts(b, 0xfe, 0xff)) return "utf-16be";
  const s = b.subarray(0, 65536);
  let odd = 0, even = 0, strange = 0, high = 0;
  for (let i = 0; i < s.length; i++) {
    if (s[i] === 0) i % 2 ? odd++ : even++;
    else if (s[i] < 32 && ![9, 10, 12, 13, 26, 27].includes(s[i])) strange++;
    else if (s[i] > 127) high++;
  }
  if (odd + even) {
    // Tekst łaciński w UTF-16 bez znacznika ma zera prawie wyłącznie w jednej połowie bajtów.
    const half = s.length / 2;
    if (s.length > 3 && odd > half * 0.7 && even < half * 0.05) return "utf-16le";
    if (s.length > 3 && even > half * 0.7 && odd < half * 0.05) return "utf-16be";
    return null;
  }
  if (strange > s.length * 0.05) return null;
  if (!high) { if (b.length === s.length) return "utf-8"; }
  try { new TextDecoder("utf-8", { fatal: true }).decode(b, { stream: !!partial }); return "utf-8"; } catch { /* starsze kodowanie */ }
  if (high > s.length * 0.5 && s.length > 200) return null; // skompresowane albo zaszyfrowane
  const score = cs => {
    let n = 0;
    for (const c of decodeAs(s, cs)) if (c > "\x7f") n += "ąćęłńóśźżĄĆĘŁŃÓŚŹŻ".includes(c) ? 3 : /[\p{L}„”–—…°§€«»’]/u.test(c) ? 0 : -2;
    return n;
  };
  return ["windows-1250", "iso-8859-2", "cp852"].map(c => [score(c), c]).reduce((a, x) => x[0] > a[0] ? x : a)[1];
}

// ---- czytanie po kawałku ----

/** Plik na serwerze, z którego można wziąć dowolny kawałek. */
class Remote {
  constructor(path) { this.path = path; }
  async read(from, len) {
    let r;
    try { r = await fetch(viewUrl(this.path) + "&from=" + from + "&len=" + len); } catch { throw new ApiError(0, "Serwer nie odpowiada. Sprawdź połączenie i spróbuj ponownie."); }
    if (r.status === 401) signedOut();
    if (!r.ok) throw new ApiError(r.status, (await r.json().catch(() => ({}))).error || "Błąd serwera " + r.status);
    this.size = Number(r.headers.get("X-Size"));
    this.rev = Number(r.headers.get("X-Rev"));
    return new Uint8Array(await r.arrayBuffer());
  }
  /** Większy kawałek w kilku żądaniach. */
  async all(from, len) {
    const out = new Uint8Array(len);
    for (let n = 0; n < len;) {
      const b = await this.read(from + n, len - n);
      if (!b.length) throw new Error("Plik zmienił się w trakcie czytania. Otwórz go jeszcze raz.");
      out.set(b, n);
      n += b.length;
    }
    return out;
  }
}

/** Rozpakowuje dane, ale nie więcej niż `max` bajtów: mały plik może kryć ogromną zawartość. */
async function inflate(bytes, how, max) {
  const reader = new Blob([bytes]).stream().pipeThrough(new DecompressionStream(how)).getReader(), parts = [];
  let n = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    parts.push(value);
    n += value.length;
    if (n > max) { reader.cancel(); throw new Error("Po rozpakowaniu ten plik jest za duży, żeby go tu pokazać."); }
  }
  const out = new Uint8Array(n);
  n = 0;
  for (const p of parts) { out.set(p, n); n += p.length; }
  return out;
}

/** Spis plików z archiwum ZIP. Czyta tylko jego koniec, więc rozmiar archiwum nie ma znaczenia. */
async function zipList(file) {
  const tail = await file.all(Math.max(0, file.size - 66000), Math.min(file.size, 66000)), d = new DataView(tail.buffer);
  let e = tail.length - 22;
  while (e >= 0 && d.getUint32(e, true) !== 0x06054b50) e--;
  if (e < 0) throw new Error("To archiwum jest uszkodzone albo niepełne.");
  const len = d.getUint32(e + 12, true), at = d.getUint32(e + 16, true);
  if (at === 0xffffffff || len > 32 << 20 || at + len > file.size) throw new Error("Tego archiwum nie da się tu pokazać.");
  const b = await file.all(at, len), v = new DataView(b.buffer), out = [];
  for (let i = 0; i + 46 <= b.length && v.getUint32(i, true) === 0x02014b50;) {
    const n = v.getUint16(i + 28, true), raw = b.subarray(i + 46, i + 46 + n);
    let name;
    try { name = new TextDecoder("utf-8", { fatal: true }).decode(raw); } catch { name = decodeAs(raw, "cp852"); }
    out.push({ name, method: v.getUint16(i + 10, true), secret: !!(v.getUint16(i + 8, true) & 1), packed: v.getUint32(i + 20, true), size: v.getUint32(i + 24, true), at: v.getUint32(i + 42, true) });
    i += 46 + n + v.getUint16(i + 30, true) + v.getUint16(i + 32, true);
  }
  return out;
}
async function zipRead(file, x, max = WHOLE) {
  if (x.secret) throw new Error("Ten plik jest zaszyfrowany hasłem.");
  if (![0, 8].includes(x.method)) throw new Error("Tego sposobu kompresji przeglądarka nie zna.");
  if (Math.max(x.size, x.packed) > max) throw new Error("Ten plik jest za duży, żeby go tu otworzyć.");
  const h = new DataView((await file.all(x.at, 30)).buffer);
  const data = await file.all(x.at + 30 + h.getUint16(26, true) + h.getUint16(28, true), x.packed);
  return x.method ? inflate(data, "deflate-raw", max) : data;
}

/** Sam tekst z dokumentu Worda albo LibreOffice. */
function documentText(xml) {
  const d = new DOMParser().parseFromString(xml, "text/xml"), out = [];
  const walk = (n, line) => {
    for (const c of n.childNodes) {
      if (c.nodeType === 3) { if (n.localName !== "instrText" && (n.localName === "t" || !xml.includes("w:document"))) line.push(c.data); continue; }
      if (c.localName === "p" || c.localName === "h") { const l = []; walk(c, l); out.push(l.join("")); } else if (c.localName === "tab") line.push("\t");
      else if (c.localName === "br" || c.localName === "line-break") line.push("\n"); else if (c.localName === "s") line.push(" "); else walk(c, line);
    }
  };
  const body = [...d.getElementsByTagName("*")].find(n => n.localName === "body");
  if (!body) throw new Error("Nie udało się odczytać tego dokumentu.");
  walk(body, []);
  return out.join("\n") + "\n";
}

// ---- bajty ----

const HEX_PAGE = 16384;
function hexText(b, from) {
  const out = [];
  for (let i = 0; i < b.length; i += 16) {
    const r = [...b.subarray(i, i + 16)], h = r.map(x => x.toString(16).padStart(2, "0"));
    out.push((from + i).toString(16).padStart(8, "0") + "  " + (h.slice(0, 8).join(" ") + "  " + h.slice(8).join(" ")).padEnd(49) + "  " + r.map(x => x > 31 && x < 127 ? String.fromCharCode(x) : "·").join(""));
  }
  return out.join("\n");
}
/** Podgląd bajtów strona po stronie. */
function hexView(file, line) {
  const pages = Math.max(1, Math.ceil(file.size / HEX_PAGE)), box = el("pre", { class: "hex card", tabindex: "0" }), info = el("span", { class: "soft small" });
  let n = 0;
  const show = async to => {
    n = Math.min(pages - 1, Math.max(0, to));
    box.textContent = hexText(await file.all(n * HEX_PAGE, Math.min(HEX_PAGE, file.size - n * HEX_PAGE)), n * HEX_PAGE);
    box.scrollTop = 0;
    info.textContent = "strona " + (n + 1) + " z " + pages + " · " + size(file.size);
    back.disabled = !n;
    next.disabled = n === pages - 1;
  };
  const step = (label, by) => el("button", { type: "button", class: "quiet", onclick: () => show(n + by).catch(failed) }, label), back = step("‹ poprzednia", -1), next = step("następna ›", 1);
  show(0).catch(failed);
  return [line(), box, el("div", { class: "steps" }, back, info, next)];
}
