// Lost at Sea — 2D Shallow-Water & Buoyancy Physics Engine (Desktop + Mobile)
window.initLostAtSea = function (canvasId) {
  const canvas = document.getElementById(canvasId);
  if (!canvas) return;
  if (window.__lostSeaCleanup) {
    try { window.__lostSeaCleanup(); } catch (_) {}
  }

  const ctx = canvas.getContext('2d');
  let W = 0, H = 0, dpr = Math.min(window.devicePixelRatio || 1, 2);
  let rafId = 0;

  // Water spring simulation
  const COLS = 140;
  let springs = [];
  let waterBaseY = 0;

  function initSprings() {
    springs = Array.from({ length: COLS }, () => ({ y: 0, v: 0 }));
  }

  // Floating 4-0-4 digits
  let digits = [];
  function initDigits() {
    const cx = W * 0.5;
    const spread = Math.min(170, W * 0.24);
    const size = Math.max(66, Math.min(118, W * 0.12));
    digits = [
      { ch: '4', x: cx - spread, y: waterBaseY - 14, vx: 0, vy: 0, angle: -0.08, va: 0, size, grabbed: false },
      { ch: '0', x: cx,          y: waterBaseY + 12, vx: 0, vy: 0, angle:  0.05, va: 0, size, grabbed: false },
      { ch: '4', x: cx + spread, y: waterBaseY - 8,  vx: 0, vy: 0, angle:  0.09, va: 0, size, grabbed: false },
    ];
  }

  // Particles: splashes & bubbles
  let droplets = [];
  let bubbles = [];
  let fishes = [];
  let crab = { x: 120, vx: 0.45, legPhase: 0 };

  function initCritters() {
    fishes = Array.from({ length: 6 }, (_, i) => ({
      x: Math.random() * W,
      y: waterBaseY + 45 + Math.random() * Math.max(40, H - waterBaseY - 85),
      vx: (i % 2 === 0 ? 1 : -1) * (0.45 + Math.random() * 0.7),
      size: 6 + Math.random() * 6,
      hue: i % 2 === 0 ? '#60a5fa' : '#38bdf8',
    }));
    bubbles = Array.from({ length: 14 }, () => ({
      x: Math.random() * W,
      y: waterBaseY + 30 + Math.random() * 120,
      r: 1.5 + Math.random() * 3,
      vy: -(0.4 + Math.random() * 0.8),
    }));
  }

  function resize() {
    const rect = canvas.getBoundingClientRect();
    W = Math.max(320, rect.width || window.innerWidth);
    H = Math.max(300, rect.height || window.innerHeight);
    canvas.width = Math.round(W * dpr);
    canvas.height = Math.round(H * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    waterBaseY = H * 0.56;
    if (!springs.length) initSprings();
    if (!digits.length) initDigits();
    if (!fishes.length) initCritters();
  }

  function splashAt(x, strength) {
    const idx = Math.max(1, Math.min(COLS - 2, Math.round((x / W) * (COLS - 1))));
    for (let k = -3; k <= 3; k++) {
      const i = idx + k;
      if (i >= 0 && i < COLS) {
        springs[i].v += strength * Math.exp(-(k * k) / 4);
      }
    }
    const count = Math.min(12, Math.max(3, Math.round(Math.abs(strength) * 0.45)));
    const wy = waterYAt(x);
    for (let i = 0; i < count; i++) {
      droplets.push({
        x: x + (Math.random() - 0.5) * 24,
        y: wy - 4,
        vx: (Math.random() - 0.5) * 4.5,
        vy: -(2.5 + Math.random() * 5.2),
        r: 1.8 + Math.random() * 2.4,
      });
    }
  }

  function waterYAt(x) {
    const f = Math.max(0, Math.min(COLS - 1.001, (x / W) * (COLS - 1)));
    const i = Math.floor(f);
    const t = f - i;
    return waterBaseY + springs[i].y * (1 - t) + springs[i + 1].y * t;
  }

  // Public controls
  window.__lostSeaActions = {
    sendWave: function () {
      splashAt(W * 0.12, 26);
      setTimeout(() => splashAt(W * 0.88, 22), 180);
    },
    tossDigits: function () {
      digits.forEach((d, idx) => {
        d.vy = -(9 + Math.random() * 5);
        d.vx = (idx - 1) * 2.5 + (Math.random() - 0.5) * 3;
        d.va = (Math.random() - 0.5) * 0.14;
      });
      splashAt(W * 0.5, 24);
    },
    reset: function () {
      initSprings();
      initDigits();
      droplets = [];
    },
    enableTilt: function () {
      if (typeof DeviceMotionEvent !== 'undefined' && typeof DeviceMotionEvent.requestPermission === 'function') {
        DeviceMotionEvent.requestPermission().catch(() => {});
      }
    },
  };

  // Pointer grab / splash
  let activeDigit = null;
  let lastPtr = { x: 0, y: 0 };

  function getPos(e) {
    const r = canvas.getBoundingClientRect();
    const pt = e.touches ? e.touches[0] : e;
    return { x: pt.clientX - r.left, y: pt.clientY - r.top };
  }

  function onDown(e) {
    const p = getPos(e);
    lastPtr = p;
    for (let i = digits.length - 1; i >= 0; i--) {
      const d = digits[i];
      if (Math.hypot(p.x - d.x, p.y - d.y) < d.size * 0.55) {
        d.grabbed = true;
        activeDigit = d;
        return;
      }
    }
    splashAt(p.x, 18);
  }

  function onMove(e) {
    const p = getPos(e);
    if (activeDigit) {
      activeDigit.vx = (p.x - lastPtr.x) * 0.75;
      activeDigit.vy = (p.y - lastPtr.y) * 0.75;
      activeDigit.x = p.x;
      activeDigit.y = p.y;
    } else if (e.buttons === 1 || e.touches) {
      splashAt(p.x, Math.max(-14, Math.min(14, (p.y - lastPtr.y) * 0.7)));
    }
    lastPtr = p;
  }

  function onUp() {
    if (activeDigit) {
      activeDigit.grabbed = false;
      activeDigit = null;
    }
  }

  // Desktop window shake detection
  let lastSX = window.screenX, lastSY = window.screenY;
  const shakeCheck = setInterval(() => {
    const dx = window.screenX - lastSX;
    const dy = window.screenY - lastSY;
    lastSX = window.screenX;
    lastSY = window.screenY;
    const mag = Math.hypot(dx, dy);
    if (mag > 18) {
      splashAt(dx > 0 ? W * 0.2 : W * 0.8, Math.min(28, mag * 0.35));
      digits.forEach((d) => {
        d.vx += Math.max(-6, Math.min(6, -dx * 0.08));
        d.vy -= Math.min(6, mag * 0.08);
      });
    }
  }, 60);

  // Mobile shake / tilt
  let lastShakeTime = 0;
  function onDeviceMotion(e) {
    const acc = e.accelerationIncludingGravity;
    if (!acc) return;
    const now = Date.now();
    if (Math.abs(acc.x || 0) > 14 && now - lastShakeTime > 260) {
      lastShakeTime = now;
      splashAt(acc.x > 0 ? W * 0.25 : W * 0.75, 22);
      digits.forEach((d) => { d.vy -= 5; d.vx += (acc.x > 0 ? -3 : 3); });
    }
  }

  let tick = 0;
  function step() {
    tick += 0.03;

    // Gentle ambient tide
    springs[2].v += Math.sin(tick * 1.4) * 0.22;
    springs[COLS - 3].v += Math.cos(tick * 1.1) * 0.18;

    // Spring-damper update
    const k = 0.024, damp = 0.028, spread = 0.24;
    for (let i = 0; i < COLS; i++) {
      const a = -k * springs[i].y - damp * springs[i].v;
      springs[i].v += a;
      springs[i].y += springs[i].v;
    }
    for (let pass = 0; pass < 2; pass++) {
      for (let i = 0; i < COLS; i++) {
        if (i > 0) {
          const dl = spread * (springs[i].y - springs[i - 1].y);
          springs[i - 1].v += dl;
        }
        if (i < COLS - 1) {
          const dr = spread * (springs[i].y - springs[i + 1].y);
          springs[i + 1].v += dr;
        }
      }
    }

    // Digits buoyancy & collision
    for (const d of digits) {
      if (d.grabbed) continue;
      const wy = waterYAt(d.x);
      const prevSub = d.y > wy;
      d.vy += 0.38; // gravity
      const depth = d.y + d.size * 0.18 - wy;
      if (depth > 0) {
        d.vy -= Math.min(1.4, depth * 0.022);
        d.vx *= 0.94;
        d.vy *= 0.92;
        const slope = (waterYAt(d.x + 12) - waterYAt(d.x - 12)) / 24;
        d.va += (slope * 0.35 - d.angle) * 0.06;
        if (!prevSub && d.vy > 2.5) splashAt(d.x, Math.min(20, d.vy * 2.2));
      } else {
        d.vx *= 0.99;
      }
      d.va *= 0.92;
      d.x += d.vx;
      d.y += d.vy;
      d.angle += d.va;
      if (d.x < d.size * 0.45) { d.x = d.size * 0.45; d.vx *= -0.6; }
      if (d.x > W - d.size * 0.45) { d.x = W - d.size * 0.45; d.vx *= -0.6; }
      if (d.y > H - 48) { d.y = H - 48; d.vy *= -0.45; }
    }

    // Droplets & bubbles
    droplets = droplets.filter((p) => {
      p.vy += 0.28;
      p.x += p.vx;
      p.y += p.vy;
      return p.y < waterYAt(p.x) + 12;
    });
    for (const b of bubbles) {
      b.y += b.vy;
      b.x += Math.sin(tick * 2 + b.y * 0.05) * 0.35;
      if (b.y < waterYAt(b.x) + 6) {
        b.y = H - 26;
        b.x = Math.random() * W;
      }
    }
    for (const f of fishes) {
      f.x += f.vx;
      if (f.x < -20) f.x = W + 20;
      if (f.x > W + 20) f.x = -20;
    }
    crab.x += crab.vx;
    crab.legPhase += 0.18;
    if (crab.x < 40 || crab.x > W - 40) crab.vx *= -1;
  }

  function draw() {
    ctx.clearRect(0, 0, W, H);

    // Back kelp seaweed
    ctx.lineCap = 'round';
    for (let kx = 40; kx < W; kx += Math.max(95, W / 7)) {
      const sway = Math.sin(tick * 1.6 + kx) * 10;
      ctx.strokeStyle = 'rgba(22, 101, 52, 0.55)';
      ctx.lineWidth = 5;
      ctx.beginPath();
      ctx.moveTo(kx, H - 18);
      ctx.quadraticCurveTo(kx + sway, H - 65, kx - sway * 0.6, H - 110);
      ctx.stroke();
    }

    // Floating 4-0-4 digits (drawn behind front water sheen)
    for (const d of digits) {
      ctx.save();
      ctx.translate(d.x, d.y);
      ctx.rotate(d.angle);
      ctx.font = `900 ${d.size}px "Plus Jakarta Sans", "Inter", system-ui, sans-serif`;
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.shadowColor = 'rgba(0, 0, 0, 0.35)';
      ctx.shadowBlur = 14;
      ctx.fillStyle = '#e2f1f8';
      ctx.fillText(d.ch, 0, 0);
      ctx.lineWidth = 2.5;
      ctx.strokeStyle = 'rgba(148, 210, 235, 0.75)';
      ctx.strokeText(d.ch, 0, 0);
      ctx.restore();
    }

    // Translucent ocean body
    const waterGrad = ctx.createLinearGradient(0, waterBaseY - 20, 0, H);
    waterGrad.addColorStop(0, 'rgba(14, 116, 144, 0.52)');
    waterGrad.addColorStop(0.55, 'rgba(15, 76, 92, 0.72)');
    waterGrad.addColorStop(1, 'rgba(8, 47, 73, 0.88)');

    ctx.beginPath();
    ctx.moveTo(0, H);
    for (let i = 0; i < COLS; i++) {
      const x = (i / (COLS - 1)) * W;
      ctx.lineTo(x, waterBaseY + springs[i].y);
    }
    ctx.lineTo(W, H);
    ctx.closePath();
    ctx.fillStyle = waterGrad;
    ctx.fill();

    // Glowing foam crest
    ctx.beginPath();
    for (let i = 0; i < COLS; i++) {
      const x = (i / (COLS - 1)) * W;
      const y = waterBaseY + springs[i].y;
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    }
    ctx.strokeStyle = 'rgba(186, 230, 253, 0.85)';
    ctx.lineWidth = 3;
    ctx.stroke();

    // Fish
    for (const f of fishes) {
      ctx.save();
      ctx.translate(f.x, f.y);
      if (f.vx < 0) ctx.scale(-1, 1);
      ctx.fillStyle = f.hue;
      ctx.beginPath();
      ctx.ellipse(0, 0, f.size, f.size * 0.52, 0, 0, Math.PI * 2);
      ctx.fill();
      ctx.beginPath();
      ctx.moveTo(-f.size * 0.8, 0);
      ctx.lineTo(-f.size * 1.4, -f.size * 0.45);
      ctx.lineTo(-f.size * 1.4, f.size * 0.45);
      ctx.closePath();
      ctx.fill();
      ctx.restore();
    }

    // Bubbles & splash droplets
    ctx.fillStyle = 'rgba(224, 242, 254, 0.65)';
    for (const b of bubbles) {
      ctx.beginPath();
      ctx.arc(b.x, b.y, b.r, 0, Math.PI * 2);
      ctx.fill();
    }
    ctx.fillStyle = 'rgba(224, 242, 254, 0.9)';
    for (const p of droplets) {
      ctx.beginPath();
      ctx.arc(p.x, p.y, p.r, 0, Math.PI * 2);
      ctx.fill();
    }

    // Seabed sand
    const sandGrad = ctx.createLinearGradient(0, H - 26, 0, H);
    sandGrad.addColorStop(0, '#c2a77d');
    sandGrad.addColorStop(1, '#92744a');
    ctx.fillStyle = sandGrad;
    ctx.fillRect(0, H - 22, W, 22);

    // Crab on seabed
    ctx.save();
    ctx.translate(crab.x, H - 24);
    ctx.fillStyle = '#ea580c';
    ctx.beginPath();
    ctx.ellipse(0, 0, 12, 8, 0, 0, Math.PI * 2);
    ctx.fill();
    ctx.strokeStyle = '#c2410c';
    ctx.lineWidth = 2;
    for (const s of [-1, 1]) {
      const wob = Math.sin(crab.legPhase + s) * 2.5;
      ctx.beginPath();
      ctx.moveTo(s * 9, 2);
      ctx.lineTo(s * 16, 7 + wob);
      ctx.stroke();
    }
    ctx.restore();
  }

  function loop() {
    step();
    draw();
    rafId = requestAnimationFrame(loop);
  }

  resize();
  window.addEventListener('resize', resize);
  canvas.addEventListener('mousedown', onDown);
  window.addEventListener('mousemove', onMove);
  window.addEventListener('mouseup', onUp);
  canvas.addEventListener('touchstart', onDown, { passive: true });
  canvas.addEventListener('touchmove', onMove, { passive: true });
  canvas.addEventListener('touchend', onUp);
  window.addEventListener('devicemotion', onDeviceMotion);

  rafId = requestAnimationFrame(loop);

  window.__lostSeaCleanup = function () {
    cancelAnimationFrame(rafId);
    clearInterval(shakeCheck);
    window.removeEventListener('resize', resize);
    canvas.removeEventListener('mousedown', onDown);
    window.removeEventListener('mousemove', onMove);
    window.removeEventListener('mouseup', onUp);
    canvas.removeEventListener('touchstart', onDown);
    canvas.removeEventListener('touchmove', onMove);
    canvas.removeEventListener('touchend', onUp);
    window.removeEventListener('devicemotion', onDeviceMotion);
  };
};
