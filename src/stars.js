// Stationary points with independent, soft light cycles. No lines or moving trails.
(() => {
  const canvas = document.getElementById("stars");
  const ctx = canvas?.getContext("2d");
  if (!ctx) return;

  const panel = canvas.parentElement;
  const still = matchMedia("(prefers-reduced-motion: reduce)");
  const random = (min, max) => min + Math.random() * (max - min);
  const points = [];
  const starScale = .75;
  let width, height, timer, frame;
  let layoutChanged = true;

  // Share a single blue glow sprite. Only size and brightness vary per star.
  const halo = document.createElement("canvas");
  halo.width = halo.height = 128;
  const map = halo.getContext("2d");
  const glow = map.createRadialGradient(64, 64, 0, 64, 64, 64);
  glow.addColorStop(0, "#ffffff");
  glow.addColorStop(.07, "#d5ecfffc");
  glow.addColorStop(.14, "#92deffda");
  glow.addColorStop(.25, "#3ea5ff9f");
  glow.addColorStop(.44, "#3ea5ff5a");
  glow.addColorStop(.69, "#3ea5ff23");
  glow.addColorStop(1, "#3ea5ff00");
  map.fillStyle = glow;
  map.fillRect(0, 0, 128, 128);

  function point() {
    const edge = Math.random() < .24;
    const left = Math.random() < .5;
    return {
      x: edge ? (left ? random(.012, .042) : random(.958, .988)) : random(.014, .986),
      y: random(.014, .986),
      radius: .56 + Math.pow(Math.random(), 2.1) * 1.64,
      period: random(3100, 7900),
      phase: Math.random(),
      duration: random(.43, .86),
      peak: random(.76, 1),
      visible: true,
    };
  }

  // Keep the changing points away from the actual controls and captions.
  function layout() {
    const box = canvas.getBoundingClientRect();
    const avoid = [];
    for (const node of panel.querySelectorAll("button, input, textarea, label, small, .status, #version, #path-note, #history-title, #history-empty, .notice .view > :not(.actions)")) {
      if (!node.getClientRects().length) continue;
      let area = node.getBoundingClientRect();
      if (node.matches("small, label, p, h2")) {
        const range = document.createRange();
        range.selectNodeContents(node);
        area = range.getBoundingClientRect();
      }
      if (area.width && area.height) avoid.push(area);
    }
    for (const star of points) {
      const x = box.x + width * star.x;
      const y = box.y + height * star.y;
      const pad = 2 + star.radius * starScale;
      star.visible = !avoid.some(r => x > r.left - pad && x < r.right + pad &&
        y > r.top - pad && y < r.bottom + pad);
    }
    layoutChanged = false;
  }

  function paint(now) {
    frame = 0;
    if (document.hidden || !width || !height) return;
    if (layoutChanged) layout();
    ctx.clearRect(0, 0, width, height);
    for (const star of points) {
      if (!star.visible) continue;
      const t = ((now / star.period + star.phase) % 1) / star.duration;
      const light = still.matches ? .25 + .55 * star.phase :
        t < 1 ? Math.sin(Math.PI * t) ** 2 : 0;
      if (light < .015) continue;
      const x = star.x * width;
      const y = star.y * height;
      const radius = starScale * star.radius * (.66 + .34 * light);
      const spread = starScale * (4.7 + star.radius * 6) * (.55 + light * .5);
      ctx.globalAlpha = .84 * star.peak * light * Math.min(1, star.radius * .68);
      ctx.drawImage(halo, x - spread, y - spread, spread * 2, spread * 2);
      ctx.globalAlpha = Math.min(1, 1.3 * star.peak * light);
      ctx.fillStyle = "#d5ecff";
      ctx.beginPath();
      ctx.arc(x, y, radius, 0, 2 * Math.PI);
      ctx.fill();
    }
    ctx.globalAlpha = 1;
    if (!still.matches) timer = setTimeout(schedule, 48);
  }

  function schedule() {
    clearTimeout(timer);
    if (!frame && !document.hidden) frame = requestAnimationFrame(paint);
  }

  function invalidate() {
    layoutChanged = true;
    if (still.matches) schedule();
  }

  function resize() {
    width = canvas.clientWidth;
    height = canvas.clientHeight;
    const scale = Math.min(devicePixelRatio, 2);
    canvas.width = Math.round(width * scale);
    canvas.height = Math.round(height * scale);
    ctx.setTransform(scale, 0, 0, scale, 0, 0);
    const density = Math.max(48, Math.min(240, width * height / 1420));
    const count = Math.round(density * .7);
    while (points.length < count) points.push(point());
    points.length = count;
    layoutChanged = true;
    schedule();
  }

  new ResizeObserver(resize).observe(canvas);
  new MutationObserver(invalidate).observe(panel, {subtree: true, attributes: true, attributeFilter: ["hidden"]});
  panel.addEventListener("scroll", invalidate, true);
  document.fonts.ready.then(invalidate);
  still.addEventListener("change", schedule);
  document.addEventListener("visibilitychange", () => {
    clearTimeout(timer);
    cancelAnimationFrame(frame);
    frame = 0;
    if (!document.hidden) resize();
  });
})();
