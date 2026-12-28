"use strict";
// A separate file in the page header: the theme is known before anything is drawn, so nothing flashes.
const lightSystem = matchMedia("(prefers-color-scheme: light)");
/** The user's choice: `dark`, `light` or `system`, i.e. the same as in the browser. */
function themeChoice() {
  try { const t = localStorage.getItem("theme"); return t === "light" || t === "system" ? t : "dark"; } catch { return "dark"; }
}
function showTheme(t = themeChoice()) {
  document.documentElement.dataset.theme = t === "system" ? lightSystem.matches ? "light" : "dark" : t;
}
lightSystem.addEventListener("change", () => showTheme());
showTheme();
