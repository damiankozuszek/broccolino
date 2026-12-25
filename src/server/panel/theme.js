"use strict";
// Osobny plik w nagłówku strony: motyw jest znany przed pierwszym narysowaniem, więc nic nie mignie.
try { document.documentElement.dataset.theme = localStorage.getItem("theme") === "light" ? "light" : "dark"; } catch { /* bez pamięci zostaje ciemny */ }
