"use strict";
// Osobny plik w nagłówku strony: motyw jest znany przed pierwszym narysowaniem, więc nic nie mignie.
const lightSystem = matchMedia("(prefers-color-scheme: light)");
/** Wybór użytkownika: `dark`, `light` albo `system`, czyli taki jak w przeglądarce. */
function themeChoice() {
  try { const t = localStorage.getItem("theme"); return t === "light" || t === "system" ? t : "dark"; } catch { return "dark"; }
}
function showTheme(t = themeChoice()) {
  document.documentElement.dataset.theme = t === "system" ? lightSystem.matches ? "light" : "dark" : t;
}
lightSystem.addEventListener("change", () => showTheme());
showTheme();
