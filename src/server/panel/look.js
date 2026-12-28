"use strict";
// Changing the look: the picture of a person, and the name, logo and colours of the whole installation. Pictures are made
// smaller here and always leave the browser as PNG, so the server does not have to understand any other kind.

/** Lets the person choose a picture from the disk; gives nothing when they changed their mind. */
const askPicture = () => new Promise((done, fail) => {
  const i = el("input", { type: "file", accept: "image/*" });
  i.addEventListener("cancel", () => done(null));
  i.addEventListener("change", async () => {
    const f = i.files[0], img = new Image();
    if (!f) return done(null);
    img.src = URL.createObjectURL(f);
    try { await img.decode(); } catch { return fail(new Error(T("This file is not a picture the browser can show."))); } finally { URL.revokeObjectURL(img.src); }
    // Drawings without a size of their own, and drawings in general, can be made as large as needed.
    done({ img, vector: f.type === "image/svg+xml", w: img.naturalWidth || 512, h: img.naturalHeight || 512 });
  });
  i.click();
});
const png = canvas => canvas.toDataURL("image/png").split(",")[1];

/** The picture as PNG within `w` × `h`; `square` adds transparent edges. */
function shrink(p, w, h, square) {
  const k = Math.min(w / p.w, h / p.h, p.vector ? Infinity : 1), [dw, dh] = [Math.max(1, Math.round(p.w * k)), Math.max(1, Math.round(p.h * k))];
  const side = Math.max(dw, dh), c = el("canvas", { width: square ? side : dw, height: square ? side : dh }), x = c.getContext("2d");
  x.imageSmoothingQuality = "high";
  x.drawImage(p.img, (c.width - dw) / 2, (c.height - dh) / 2, dw, dh);
  return png(c);
}

// ---- the picture of a person ----

const SIDE = 256;
/** Choosing the part of a photograph: dragging moves it, the slider and the mouse wheel zoom. */
function cropper(p) {
  const c = el("canvas", { class: "crop", width: SIDE, height: SIDE, tabindex: 0, role: "img", "aria-label": T("Drag the picture to move it") }), ctx = c.getContext("2d");
  const zoom = el("input", { type: "range", min: 1, max: 5, step: 0.01, value: 1 });
  let [x, y] = [p.w / 2, p.h / 2]; // the point of the picture in the middle
  const draw = () => {
    const k = Math.max(SIDE / p.w, SIDE / p.h) * zoom.value, half = SIDE / 2 / k;
    x = Math.max(half, Math.min(p.w - half, x));
    y = Math.max(half, Math.min(p.h - half, y));
    ctx.clearRect(0, 0, SIDE, SIDE);
    ctx.imageSmoothingQuality = "high";
    ctx.drawImage(p.img, SIDE / 2 - x * k, SIDE / 2 - y * k, p.w * k, p.h * k);
    return k;
  };
  const move = (dx, dy) => { const k = draw(); x -= dx / k; y -= dy / k; draw(); };
  c.addEventListener("pointerdown", e => c.setPointerCapture(e.pointerId));
  c.addEventListener("pointermove", e => { if (c.hasPointerCapture(e.pointerId)) move(e.movementX, e.movementY); });
  c.addEventListener("wheel", e => { e.preventDefault(); zoom.value = zoom.value * (e.deltaY < 0 ? 1.1 : 1 / 1.1); draw(); }, { passive: false });
  c.addEventListener("keydown", e => {
    const by = { ArrowLeft: [10, 0], ArrowRight: [-10, 0], ArrowUp: [0, 10], ArrowDown: [0, -10] }[e.key];
    if (by) { e.preventDefault(); move(...by); }
  });
  zoom.addEventListener("input", draw);
  draw();
  return { canvas: c, box: el("div", {}, c, el("label", {}, T("Zoom"), zoom)) };
}

function avatarDialog() {
  const save = body => async () => {
    me.avatar = (await api("avatar", null, body())).avatar;
    $("me").replaceChildren(avatar(me.avatar));
    dialog.close();
    await render();
  };
  const seeds = () => Array.from({ length: 12 }, () => [...crypto.getRandomValues(new Uint8Array(12))].map(b => b.toString(16).padStart(2, "0")).join(""));
  let chosen = null;
  const faces = el("div", { class: "faces", role: "radiogroup", "aria-label": T("Drawn pictures") });
  const ok = action(T("Save"), "", save(() => ({ seed: chosen })));
  const others = () => {
    faces.replaceChildren(...seeds().map((s, i) => el("button", { type: "button", role: "radio", "aria-checked": "false", "aria-label": String(i + 1), onclick: e => {
      chosen = s;
      ok.disabled = false;
      for (const b of faces.children) b.setAttribute("aria-checked", b === e.currentTarget);
    } }, avatar(s))));
    chosen = null;
    ok.disabled = true;
  };
  others();
  openDialog(T("Your picture"),
    el("p", { class: "soft" }, T("People you share files with see it, and so do the administrators.")),
    el("div", { class: "bar" }, el("p", {}, T("Choose a drawn one or your own photograph.")), action(T("Your own picture…"), "quiet", async () => {
      const picture = await askPicture();
      if (!picture) return;
      const p = cropper(picture);
      openDialog(T("Your picture"), p.box, el("div", { class: "foot" }, closeButton(T("Cancel")), action(T("Save"), "", save(() => ({ picture: png(p.canvas) })))));
    })),
    faces,
    el("div", { class: "foot" }, action(T("The first one"), "quiet", save(() => ({}))), action(T("Show others"), "quiet", others), closeButton(T("Cancel")), ok));
}

// ---- the look of the installation ----

/** Ready pairs: the main colour, and that of the background and the texts. The first is the original look. */
const PAIRS = [["", ""], ["#2f6fde", "#5b6b84"], ["#0e8f9c", "#3f7f86"], ["#7a4fd0", "#6d6486"], ["#c8324a", "#7d6a6c"], ["#e07b1a", "#7c7064"], ["#c99b12", "#77705c"], ["#5f6670", "#808080"]];
const GREENS = ["#5fcb70", "#5fcb70"];

function brandDialog() {
  const sheet = $("colors"), changed = {};
  let [main, tint] = [BRAND.main, BRAND.tint];
  const [nameRow, name] = input(T("Company name"), { maxlength: 40, value: BRAND.name, placeholder: "Broccolino", autocomplete: "off" });

  const boxes = {};
  /** One of the places for a picture. */
  function place(id, label, note, dark) {
    const box = el("div", { class: "place-box" + (dark ? " dark" : "") });
    const remove = action(T("Remove"), "quiet", async () => set(null));
    const show = src => {
      box.replaceChildren(src ? el("img", { src, alt: "" }) : T("none"));
      remove.hidden = !src;
    };
    const set = data => {
      changed[id] = data;
      // Not `data:`, which the page does not allow.
      show(data && URL.createObjectURL(new Blob([Uint8Array.from(atob(data), c => c.charCodeAt(0))], { type: "image/png" })));
    };
    show(BRAND[id] && "/pic/" + BRAND[id]);
    boxes[id] = set;
    return el("div", { role: "group", "aria-label": label }, el("strong", {}, label), box,
      el("div", {}, action(T("Choose…"), "quiet", async () => {
        const p = await askPicture();
        if (!p) return;
        if (id === "icon") return set(shrink(p, SIDE, SIDE, true));
        set(shrink(p, 640, 320));
        if (id === "logo") boxes.icon(shrink(p, SIDE, SIDE, true));
      }), remove),
      el("p", { class: "soft small" }, note));
  }

  const [mainRow, mainBox] = input(T("Main colour"), { type: "color" });
  const [tintRow, tintBox] = input(T("Background and text"), { type: "color" });
  const swatches = el("div", { class: "colors", role: "radiogroup", "aria-label": T("Colours") });
  const colors = (a, b) => {
    [main, tint] = [a, b];
    [mainBox.value, tintBox.value] = a ? [a, b] : GREENS;
    // The page behind and this window show the result at once.
    sheet.href = "/brand.css?" + (a ? query({ main: a, tint: b }) : "none=1");
    [...swatches.children].forEach((s, i) => s.setAttribute("aria-checked", PAIRS[i][0] === a && PAIRS[i][1] === b));
  };
  swatches.append(...PAIRS.map((p, i) => el("button", { type: "button", class: "swatch", role: "radio", "aria-label": p[0] || T("Original colours"), title: p[0] || T("Original colours"), onclick: () => colors(...PAIRS[i]) },
    svg("svg", { viewBox: "0 0 2 1", preserveAspectRatio: "none", "aria-hidden": "true" }, ...(p[0] ? p : GREENS).map((c, x) => svg("rect", { x, width: 1, height: 1, fill: c }))))));
  for (const b of [mainBox, tintBox]) b.addEventListener("input", () => colors(mainBox.value, tintBox.value));
  colors(main, tint);

  const [themeRow, theme] = select(T("Theme for people who have not chosen one"), [["dark", T("Dark")], ["light", T("Light")], ["system", T("The same as in the browser")]], BRAND.theme || "dark");
  const send = async body => {
    await api("admin/brand", null, body);
    location.reload();
  };
  dialog.addEventListener("close", () => { sheet.href = "/brand.css"; }, { once: true });
  openDialog(T("Appearance"),
    form(T("Save"), () => send({ name: name.value, main, tint, theme: theme.value, ...changed }),
      nameRow,
      el("div", { class: "places" },
        place("logo", T("Logo"), T("Replaces the broccoli on the sign-in page.")),
        place("logo_dark", T("Logo in the dark theme"), T("Not required. Useful when the first one is dark."), true),
        place("icon", T("Icon"), T("Made from the logo. Shown at the top, in the browser tab and in the program on computers."))),
      el("strong", {}, T("Colours")), swatches,
      el("div", { class: "pair" }, mainRow, tintRow),
      el("p", { class: "soft small" }, T("The panel adjusts the brightness by itself, so that every text can be read.")),
      themeRow),
    el("div", { class: "foot" }, action(T("Restore the original look"), "quiet", () => send({ logo: null, logo_dark: null, icon: null })), closeButton(T("Cancel"))));
}
