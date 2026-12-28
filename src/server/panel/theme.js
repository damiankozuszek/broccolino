"use strict";
// A separate file in the page header: the theme is known before anything is drawn, so nothing flashes.
const lightSystem = matchMedia("(prefers-color-scheme: light)");
/** The user's choice, or else the administrator's: `dark`, `light` or `system`, i.e. the same as in the browser. */
function themeChoice() {
  const known = t => ["dark", "light", "system"].includes(t);
  let own;
  try { own = localStorage.getItem("theme"); } catch { /* the browser keeps nothing */ }
  return known(own) ? own : known(BRAND.theme) ? BRAND.theme : "dark";
}
function showTheme(t = themeChoice()) {
  document.documentElement.dataset.theme = t === "system" ? lightSystem.matches ? "light" : "dark" : t;
}
lightSystem.addEventListener("change", () => showTheme());
showTheme();
