"use strict";
// Viewing images: the wheel and a pinch zoom, a swipe to the side changes the picture.

/** `turn(1 | -1)` shows the next or previous picture and tells whether there is one. */
function zoomable(frame, img, turn) {
  const MIN_SWIPE = 60, DOUBLE = 320;
  let scale = 1, x = 0, y = 0, start = null, last = null;
  const fingers = new Map();
  const limit = () => Math.max(4, 3 * img.naturalWidth / (img.clientWidth || 1));
  const clamp = (v, m) => Math.min(m, Math.max(-m, v));
  function draw(smooth) {
    img.classList.toggle("smooth", !!smooth);
    img.style.transform = "translate(" + x + "px, " + y + "px) scale(" + scale + ")";
    frame.classList.toggle("near", scale > 1);
  }
  /** The position relative to the middle of the frame, because that is where the middle of the image is. */
  const spot = (cx, cy) => { const r = frame.getBoundingClientRect(); return [cx - r.left - r.width / 2, cy - r.top - r.height / 2]; };
  function hold() {
    x = clamp(x, Math.max(0, (img.clientWidth * scale - frame.clientWidth) / 2));
    y = clamp(y, Math.max(0, (img.clientHeight * scale - frame.clientHeight) / 2));
  }
  /** Changes the zoom so that the point under the pointer or the fingers stays in place. */
  function zoom(to, [px, py], smooth) {
    const s = Math.min(limit(), Math.max(1, to)), k = s / scale;
    x = px - (px - x) * k;
    y = py - (py - y) * k;
    scale = s;
    hold();
    draw(smooth);
  }
  const flip = at => zoom(scale > 1 ? 1 : Math.min(limit(), 2.5), at, true);

  frame.addEventListener("wheel", e => {
    e.preventDefault();
    const d = e.deltaY * (e.deltaMode === 1 ? 33 : 1);
    zoom(scale * Math.exp(-clamp(d, 200) * (e.ctrlKey ? 0.01 : 0.002)), spot(e.clientX, e.clientY));
  }, { passive: false });

  /** Anew after every change in the number of fingers, so that the image does not jump. */
  function begin() {
    const p = [...fingers.values()];
    const mid = p.length > 1 ? [(p[0][0] + p[1][0]) / 2, (p[0][1] + p[1][1]) / 2] : p[0];
    start = p.length ? { mid, gap: p.length > 1 ? Math.hypot(p[0][0] - p[1][0], p[0][1] - p[1][1]) : 0, x, y, scale } : null;
  }
  let far = false, pinched = false;
  frame.addEventListener("pointerdown", e => {
    if (e.button > 0) return;
    if (!fingers.size) { far = false; pinched = false; }
    try { frame.setPointerCapture(e.pointerId); } catch { /* the pointer is already gone */ }
    fingers.set(e.pointerId, [e.clientX, e.clientY]);
    if (fingers.size > 1) pinched = true;
    begin();
  });
  frame.addEventListener("pointermove", e => {
    if (!fingers.has(e.pointerId)) return;
    fingers.set(e.pointerId, [e.clientX, e.clientY]);
    const p = [...fingers.values()];
    if (p.length > 1) {
      const mid = [(p[0][0] + p[1][0]) / 2, (p[0][1] + p[1][1]) / 2], gap = Math.hypot(p[0][0] - p[1][0], p[0][1] - p[1][1]);
      const s = Math.min(limit(), Math.max(1, start.scale * gap / (start.gap || 1))), k = s / start.scale, a = spot(...start.mid), b = spot(...mid);
      x = b[0] - (a[0] - start.x) * k;
      y = b[1] - (a[1] - start.y) * k;
      scale = s;
      hold();
      return draw();
    }
    const dx = p[0][0] - start.mid[0], dy = p[0][1] - start.mid[1];
    if (Math.hypot(dx, dy) > 8) far = true;
    if (!far) return;
    if (scale > 1) {
      x = start.x + dx;
      y = start.y + dy;
      hold();
    } else if (!pinched) x = turn(dx < 0 ? 1 : -1, true) ? dx : dx / 4;
    draw();
  });
  function end(e) {
    if (!fingers.delete(e.pointerId)) return;
    if (fingers.size) return begin();
    const moved = x;
    if (scale === 1) {
      x = y = 0;
      if (!pinched && e.type === "pointerup" && Math.abs(moved) > MIN_SWIPE && turn(moved < 0 ? 1 : -1)) return;
      draw(true);
    }
    if (far || pinched || e.type !== "pointerup") { last = null; return; }
    const now = { t: e.timeStamp, at: [e.clientX, e.clientY] };
    if (last && now.t - last.t < DOUBLE && Math.hypot(now.at[0] - last.at[0], now.at[1] - last.at[1]) < 30) { last = null; flip(spot(...now.at)); } else last = now;
  }
  frame.addEventListener("pointerup", end);
  frame.addEventListener("pointercancel", end);
  frame.addEventListener("keydown", e => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === "+" || e.key === "=") zoom(scale * 1.4, [0, 0], true);
    if (e.key === "-") zoom(scale / 1.4, [0, 0], true);
    if (e.key === "0") zoom(1, [0, 0], true);
    if (e.key === "ArrowRight") turn(1);
    if (e.key === "ArrowLeft") turn(-1);
  });
}
