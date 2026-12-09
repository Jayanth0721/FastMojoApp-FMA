(function () {
  const SPRING_COLS = 104;
  const WATER_RATIO = 0.42;
  const DT_MIN = 0.001;
  const DT_MAX = 0.033;

  window.initLostAtSea = function (canvasId, opts) {
    const canvas = document.getElementById(canvasId);
    if (!canvas) return null;
    const ctx = canvas.getContext('2d');
    if (!ctx) return null;

    const config = opts || {};
    const digits = (config.digits || '404').slice(0, 3).padEnd(3, '4').split('');
    const buoyEl = document.getElementById('lost-sea-home-buoy');
    const frostEl = document.getElementById('lost-sea-frost-overlay');
    const statusEl = document.getElementById('lost-sea-ice-status');

    let width = 1024;
    let height = 640;
    let dpr = 1;
    let time = 0;
    let lastTs = 0;
    let lastStatusText = '';

    let lastSX = typeof window.screenX === 'number' ? window.screenX : 0;
    let lastSY = typeof window.screenY === 'number' ? window.screenY : 0;
    let lastWinVx = 0;
    let lastWinVy = 0;
    let settledFrames = 0;

    let targetTiltX = 0;
    let tiltX = 0;
    let lastAccX = 0;
    let lastAccY = 0;
    let hasAcc = false;

    const waterY = new Float64Array(SPRING_COLS);
    const waterVy = new Float64Array(SPRING_COLS);
    const bodies = [];
    const card = { x: 280, y: 420, vx: 0, vy: 0, angle: -0.09, omega: 0, w: 170, h: 96, density: 0.88 };
    let dragIdx = -1;
    let dragCard = false;
    let ptrX = 0, ptrY = 0;
    let ptrActive = false, ptrDown = false;
    let dragVx = 0, dragVy = 0;

    const bubbles = Array.from({ length: 32 }, () => ({
      x: 40 + Math.random() * 880,
      y: 300 + Math.random() * 340,
      r: 1.6 + Math.random() * 3.2,
      vy: 18 + Math.random() * 30,
      wobble: Math.random() * Math.PI * 2,
    }));

    const snow = Array.from({ length: 96 }, () => ({
      x: Math.random() * 1600,
      y: Math.random() * 520,
      vy: 26 + Math.random() * 42,
      vx: -18 + Math.random() * 36,
      r: 1.1 + Math.random() * 2.5,
      alpha: 0.35 + Math.random() * 0.57,
    }));

    const fish = [
      { x: 190, yFrac: 0.62, dir: 1, speed: 48, scale: 1.05, phase: 0.2, kind: 'blue', flee: 0 },
      { x: 420, yFrac: 0.78, dir: -1, speed: 58, scale: 0.88, phase: 1.7, kind: 'clown', flee: 0 },
      { x: 640, yFrac: 0.68, dir: 1, speed: 54, scale: 0.84, phase: 3.1, kind: 'chromis', flee: 0 },
      { x: 780, yFrac: 0.83, dir: -1, speed: 44, scale: 0.95, phase: 4.4, kind: 'blue', flee: 0 },
      { x: 520, yFrac: 0.72, dir: 1, speed: 50, scale: 0.78, phase: 5.5, kind: 'coral', flee: 0 },
      { x: 310, yFrac: 0.86, dir: 1, speed: 42, scale: 0.82, phase: 2.5, kind: 'gold', flee: 0 },
    ];

    const crab = { x: 210, dir: 1, speed: 24, phase: 0, scurry: 0 };
    const pebbles = [
      { x: 0.08, rx: 14, ry: 6.5, s: '#3b3a2e' },
      { x: 0.14, rx: 9, ry: 4.5, s: '#4d4b3c' },
      { x: 0.29, rx: 11, ry: 5, s: '#323127' },
      { x: 0.44, rx: 16, ry: 6, s: '#424034' },
      { x: 0.58, rx: 10, ry: 4.8, s: '#36352b' },
      { x: 0.73, rx: 15, ry: 6.5, s: '#4b483a' },
      { x: 0.87, rx: 12, ry: 5.5, s: '#39382d' },
    ];

    const droplets = [];
    const cracks = [];
    const edgeCracks = [];
    let shards = [];

    let winter = false;
    let freezeAlpha = 0;
    let iceStress = 0;
    let shattered = false;

    let soundEnabled = false;
    let audioCtx = null;
    let lastSplashMs = 0;
    let lastCrackMs = 0;

    function seedEdgeCracks() {
      edgeCracks.length = 0;
      const origins = [
        [0, 0, 0.65], [1, 0, Math.PI - 0.65], [0, 1, -0.65], [1, 1, -Math.PI + 0.65],
        [0.5, 0, Math.PI * 0.5], [0.18, 1, -Math.PI * 0.45], [0.82, 1, -Math.PI * 0.55],
      ];
      origins.forEach(([ox, oy, baseA], ci) => {
        for (let b = 0; b < 5; b++) {
          const t0 = 0.12 + b * 0.16;
          const ang = baseA + (Math.random() - 0.5) * 1.04;
          const len = 0.09 + Math.random() * 0.15;
          const mx = Math.max(-0.02, Math.min(1.02, ox + Math.cos(ang) * len * 0.5));
          const my = Math.max(-0.02, Math.min(1.02, oy + Math.sin(ang) * len * 0.5));
          const a2 = ang + (Math.random() - 0.5) * 0.9;
          const ex = Math.max(-0.02, Math.min(1.02, mx + Math.cos(a2) * len * 0.65));
          const ey = Math.max(-0.02, Math.min(1.02, my + Math.sin(a2) * len * 0.65));
          const th = t0 * (ci < 4 ? 0.8 : 1.0);
          edgeCracks.push({ x1: ox, y1: oy, x2: mx, y2: my, t: th, w: 1.4 + Math.random() * 1.1 });
          edgeCracks.push({ x1: mx, y1: my, x2: ex, y2: ey, t: Math.min(0.95, th + 0.12), w: 1.15 });
        }
      });
    }

    function ensureAudio() {
      if (!soundEnabled) return;
      if (!audioCtx && (window.AudioContext || window.webkitAudioContext)) {
        const AC = window.AudioContext || window.webkitAudioContext;
        audioCtx = new AC();
      }
      if (audioCtx && audioCtx.state === 'suspended') audioCtx.resume().catch(() => {});
    }

    function playTone(type, f0, f1, dur, vol) {
      if (!audioCtx) return;
      const now = audioCtx.currentTime;
      const osc = audioCtx.createOscillator();
      const gain = audioCtx.createGain();
      osc.type = type;
      osc.frequency.setValueAtTime(Math.max(20, f0), now);
      osc.frequency.exponentialRampToValueAtTime(Math.max(20, f1), now + dur);
      gain.gain.setValueAtTime(Math.max(0.001, vol), now);
      gain.gain.exponentialRampToValueAtTime(0.0005, now + dur);
      osc.connect(gain); gain.connect(audioCtx.destination);
      osc.start(); osc.stop(now + dur + 0.02);
    }

    function playSplash(intensity) {
      const now = Date.now();
      if (!soundEnabled || now - lastSplashMs < 85) return;
      lastSplashMs = now; ensureAudio();
      const c = Math.max(0.2, Math.min(1.5, intensity));
      playTone('sine', 210 + c * 150, 82, 0.2, 0.048 * c);
      playTone('triangle', 460 + c * 220, 165, 0.12, 0.022 * c);
    }

    function playCrack(isShatter) {
      const now = Date.now();
      if (!soundEnabled || (!isShatter && now - lastCrackMs < 95)) return;
      lastCrackMs = now; ensureAudio();
      if (isShatter) {
        playTone('triangle', 1480, 240, 0.30, 0.09);
        playTone('sine', 2120, 410, 0.24, 0.065);
        playTone('triangle', 660, 130, 0.36, 0.075);
      } else {
        playTone('triangle', 1240, 510, 0.095, 0.048);
      }
    }

    function resize() {
      const rect = canvas.getBoundingClientRect();
      width = Math.max(320, rect.width || window.innerWidth);
      height = Math.max(420, rect.height || window.innerHeight);
      dpr = Math.max(1, Math.min(2, window.devicePixelRatio || 1));
      canvas.width = Math.floor(width * dpr);
      canvas.height = Math.floor(height * dpr);
      const baseY = height * WATER_RATIO;
      for (let i = 0; i < SPRING_COLS; i++) {
        if (waterY[i] < 40 || waterY[i] > height * 0.85) waterY[i] = baseY;
      }
      crab.x = Math.max(40, Math.min(width - 40, crab.x));
      const r = Math.max(50, Math.min(108, Math.min(width, height) * 0.145));
      for (const b of bodies) {
        b.r = r;
        b.x = Math.max(r + 16, Math.min(width - r - 16, b.x));
      }
      card.w = Math.max(112, Math.min(195, width * 0.21));
      card.h = Math.max(64, Math.min(108, card.w * 0.56));
      card.x = Math.max(card.w * 0.5 + 16, Math.min(width - card.w * 0.5 - 16, card.x));
    }

    function spawnBodies() {
      const r = Math.max(50, Math.min(108, Math.min(width, height) * 0.145));
      const gap = Math.max(115, Math.min(235, width * 0.25));
      const cx = width * 0.52;
      const wy = height * WATER_RATIO + r * 0.36;
      bodies.length = 0;
      bodies.push(
        { label: digits[0], x: Math.min(width * 0.35, Math.max(r + 22, cx - gap)), y: wy - 28, vx: 0, vy: 0, angle: -0.14, omega: 0, r, density: 0.58 },
        { label: digits[1], x: cx, y: wy + 6, vx: 0, vy: 0, angle: 0.12, omega: 0, r, density: 0.62 },
        { label: digits[2], x: Math.max(width * 0.65, Math.min(width - r - 22, cx + gap)), y: wy - 22, vx: 0, vy: 0, angle: 0.05, omega: 0, r, density: 0.56 }
      );
      card.x = Math.min(width * 0.45, Math.max(110, width * 0.34));
      card.y = height * (WATER_RATIO + 0.22);
    }

    function waterAtX(x) {
      const frac = Math.max(0, Math.min(1, x / width));
      const pos = frac * (SPRING_COLS - 1);
      const idx = Math.min(SPRING_COLS - 2, Math.floor(pos));
      const t = pos - idx;
      return waterY[idx] * (1 - t) + waterY[idx + 1] * t;
    }

    function slopeAtX(x) {
      const span = Math.max(6, width / (SPRING_COLS - 1));
      return (waterAtX(Math.min(width, x + span)) - waterAtX(Math.max(0, x - span))) / (span * 2);
    }

    function splash(x, impulse, count) {
      const col = Math.max(2, Math.min(SPRING_COLS - 3, Math.round((x / width) * (SPRING_COLS - 1))));
      const damp = winter && !shattered ? 0.12 : 1.0;
      waterVy[col] += impulse * damp;
      waterVy[col - 1] += impulse * 0.65 * damp;
      waterVy[col + 1] += impulse * 0.65 * damp;
      waterVy[col - 2] += impulse * 0.30 * damp;
      waterVy[col + 2] += impulse * 0.30 * damp;
      const wy = waterY[col];
      for (let i = 0; i < count; i++) {
        droplets.push({
          x: x + (Math.random() - 0.5) * 48,
          y: wy - 5,
          vx: (Math.random() - 0.5) * 340,
          vy: -(90 + Math.random() * 200) * Math.min(1.65, 0.4 + Math.abs(impulse) / 520),
          r: 1.8 + Math.random() * 2.4,
          life: 0.55 + Math.random() * 0.6,
          icy: winter && !shattered,
        });
      }
      if (Math.abs(impulse) > 140) playSplash(Math.abs(impulse) / 360);
    }

    function applyIceStress(impactX, delta) {
      if (!winter || shattered) return;
      iceStress = Math.min(1.0, iceStress + delta);
      const sy = waterAtX(impactX);
      const baseT = Math.max(0.02, iceStress - delta * 0.72);
      const rays = 5 + Math.floor(Math.random() * 4);
      for (let i = 0; i < rays; i++) {
        const ang = -Math.PI * 0.9 + (i / rays) * Math.PI * 1.8 + (Math.random() - 0.5) * 0.56;
        const len = 48 + Math.random() * 117;
        const mx = Math.max(4, Math.min(width - 4, impactX + Math.cos(ang) * len * 0.5 + (Math.random() - 0.5) * 28));
        const my = sy + Math.max(-14, Math.min(44, Math.sin(ang) * 24));
        const ex = Math.max(4, Math.min(width - 4, mx + Math.cos(ang) * len * 0.65 + (Math.random() - 0.5) * 36));
        const ey = my + Math.max(-16, Math.min(48, Math.sin(ang) * 28));
        cracks.push({ x1: impactX, y1: sy + (-4 + Math.random() * 16), x2: mx, y2: my, t: baseT, w: 2.1 });
        cracks.push({ x1: mx, y1: my, x2: ex, y2: ey, t: Math.min(0.95, baseT + 0.06), w: 1.35 });
      }
      for (let i = 0; i < 8; i++) {
        droplets.push({
          x: impactX + (Math.random() - 0.5) * 32, y: sy - 3,
          vx: (Math.random() - 0.5) * 260, vy: -(80 + Math.random() * 130),
          r: 1.6 + Math.random() * 1.8, life: 0.72, icy: true,
        });
      }
      if (iceStress >= 1.0) shatterIce(impactX);
      else playCrack(false);
    }

    function shatterIce(centerX) {
      if (shattered) return;
      shattered = true;
      playCrack(true);
      shards = [];
      const count = 24;
      const segW = width / count;
      for (let i = 0; i < count; i++) {
        const sx = (i + 0.5) * segW + (Math.random() - 0.5) * 24;
        const sy = waterAtX(Math.max(0, Math.min(width, sx))) + (-6 + Math.random() * 22);
        const hw = segW * (0.45 + Math.random() * 0.33);
        const hh = 10 + Math.random() * 10;
        const dir = sx >= centerX ? 1 : -1;
        shards.push({
          x: sx, y: sy,
          vx: dir * (50 + Math.random() * 140) + (Math.random() - 0.5) * 90,
          vy: -(90 + Math.random() * 220),
          angle: (Math.random() - 0.5) * 1.0,
          omega: (Math.random() - 0.5) * 11,
          pts: [
            [-hw, -hh * (0.55 + Math.random() * 0.6)],
            [hw * 0.25, -hh * (0.8 + Math.random() * 0.45)],
            [hw, -hh * (0.15 + Math.random() * 0.35)],
            [hw * 0.72, hh * (0.65 + Math.random() * 0.5)],
            [-hw * 0.55, hh * (0.75 + Math.random() * 0.45)],
          ],
          melt: 1.0, density: 0.58 + Math.random() * 0.2,
        });
      }
      for (let i = 1; i < SPRING_COLS - 1; i++) {
        const x = (i / (SPRING_COLS - 1)) * width;
        const dist = Math.min(1, Math.abs(x - centerX) / width);
        waterVy[i] += 540 * (1 - dist * 0.55);
      }
      for (const b of bodies) {
        b.vy -= 160 + Math.random() * 120;
        b.vx += (b.x >= centerX ? 1 : -1) * (90 + Math.random() * 100);
        b.omega += (Math.random() - 0.5) * 5.2;
      }
      card.vy -= 180; card.omega += (Math.random() - 0.5) * 3.6;
      for (let i = 0; i < 38; i++) {
        const sx = centerX + (Math.random() - 0.5) * width * 0.84;
        droplets.push({
          x: sx, y: waterAtX(Math.max(0, Math.min(width, sx))) - 5,
          vx: (Math.random() - 0.5) * 560, vy: -(150 + Math.random() * 250),
          r: 2 + Math.random() * 2.8, life: 0.65 + Math.random() * 0.65, icy: true,
        });
      }
    }

    function triggerShake(lat, vert) {
      const sign = lat >= 0 ? 1 : -1;
      const scale = winter && !shattered ? 0.14 : 1.0;
      for (let i = 1; i < SPRING_COLS - 1; i++) {
        const norm = i / (SPRING_COLS - 1) - 0.5;
        waterVy[i] += (norm * lat * 3.4 + sign * vert * 0.68) * scale;
      }
      const bx = lat * 1.15, by = -Math.abs(vert) * 0.72;
      for (const b of bodies) {
        b.vx += bx * (0.8 + Math.random() * 0.45);
        b.vy += by * (0.7 + Math.random() * 0.5);
        b.omega += Math.max(-2.8, Math.min(2.8, bx * 0.011));
      }
      card.vx += bx * 0.85; card.vy += by * 0.65;
      card.omega += Math.max(-2.0, Math.min(2.0, bx * 0.009));
      for (let i = 0; i < 16; i++) {
        const x = width * (0.08 + Math.random() * 0.84);
        droplets.push({
          x, y: waterAtX(x) - 6,
          vx: (Math.random() - 0.5) * 380 + bx * 0.45,
          vy: -(120 + Math.random() * 190),
          r: 1.8 + Math.random() * 2.4, life: 0.55 + Math.random() * 0.5, icy: winter,
        });
      }
      if (winter && !shattered) applyIceStress(width * (0.16 + Math.random() * 0.68), 0.28);
      else playSplash(1.05);
    }

    function step(ts) {
      const rawDt = lastTs > 0 ? (ts - lastTs) * 0.001 : 0.016;
      lastTs = ts;
      const dt = Math.max(DT_MIN, Math.min(DT_MAX, rawDt));
      time += dt;

      const sx = typeof window.screenX === 'number' ? window.screenX : lastSX;
      const sy = typeof window.screenY === 'number' ? window.screenY : lastSY;
      const wdx = sx - lastSX, wdy = sy - lastSY;
      lastSX = sx; lastSY = sy;
      if (settledFrames < 4) {
        settledFrames += 1;
        if (settledFrames === 2) resize();
      } else if (Math.abs(wdx) <= 380 && Math.abs(wdy) <= 380) {
        const vx = wdx / dt, vy = wdy / dt;
        const ax = (vx - lastWinVx) / dt, ay = (vy - lastWinVy) / dt;
        lastWinVx = vx; lastWinVy = vy;
        const speed = Math.hypot(wdx, wdy);
        if (speed > 2.0) {
          const lat = Math.max(-480, Math.min(480, -wdx * 22 - ax * 0.055));
          const vert = Math.max(-320, Math.min(320, -wdy * 12 - ay * 0.035));
          const scale = winter && !shattered ? 0.12 : 1.0;
          for (let i = 1; i < SPRING_COLS - 1; i++) {
            const norm = i / (SPRING_COLS - 1) - 0.5;
            waterVy[i] += (norm * lat + vert * 0.34) * scale * dt * 26;
          }
          for (let bi = 0; bi < bodies.length; bi++) {
            if (dragIdx !== bi) {
              bodies[bi].vx += Math.max(-260, Math.min(260, -wdx * 7.8));
              bodies[bi].vy += Math.max(-190, Math.min(190, -wdy * 5.2));
            }
          }
          if (!dragCard) {
            card.vx += Math.max(-210, Math.min(210, -wdx * 6));
            card.vy += Math.max(-160, Math.min(160, -wdy * 4.2));
          }
          if (winter && !shattered && speed > 9.0) {
            applyIceStress(width * (0.14 + Math.random() * 0.72), Math.max(0.05, Math.min(0.26, speed * 0.012)));
          }
        }
      }

      tiltX += (targetTiltX - tiltX) * (1 - Math.exp(-8 * dt));
      const targetFreeze = winter && !shattered ? 1 : 0;
      freezeAlpha += (targetFreeze - freezeAlpha) * (1 - Math.exp(-5.2 * dt));

      const subDt = dt * 0.5;
      const stiff = winter && !shattered ? 260 : 105;
      const damp = winter && !shattered ? 8.2 : 1.85;
      const spread = winter && !shattered ? 0.08 : 0.26;
      for (let s = 0; s < 2; s++) {
        for (let i = 0; i < SPRING_COLS; i++) {
          const frac = i / (SPRING_COLS - 1);
          const swell = Math.sin(frac * 5.2 + time * 1.45) * 5.2 + Math.cos(frac * 10.2 - time * 2.05) * 2.4;
          const target = height * WATER_RATIO + tiltX * (frac - 0.5) * height * 0.34 + (winter && !shattered ? swell * 0.12 : swell);
          const acc = -stiff * (waterY[i] - target) - damp * waterVy[i];
          waterVy[i] += acc * subDt;
          waterY[i] += waterVy[i] * subDt;
        }
        const ld = new Float64Array(SPRING_COLS);
        const rd = new Float64Array(SPRING_COLS);
        for (let pass = 0; pass < 2; pass++) {
          for (let i = 0; i < SPRING_COLS; i++) {
            if (i > 0) { ld[i] = spread * (waterY[i] - waterY[i - 1]); waterVy[i - 1] += ld[i]; }
            if (i + 1 < SPRING_COLS) { rd[i] = spread * (waterY[i] - waterY[i + 1]); waterVy[i + 1] += rd[i]; }
          }
          for (let i = 0; i < SPRING_COLS; i++) {
            if (i > 0) waterY[i - 1] += ld[i] * 0.5;
            if (i + 1 < SPRING_COLS) waterY[i + 1] += rd[i] * 0.5;
          }
        }
      }

      const gravity = 780;
      for (let i = 0; i < bodies.length; i++) {
        if (dragIdx === i) continue;
        const b = bodies[i];
        const wy = waterAtX(b.x);
        const sl = slopeAtX(b.x);
        if (winter && !shattered && b.y + b.r * 0.35 >= wy) {
          b.y = Math.min(b.y, wy - b.r * 0.14);
          b.vy = Math.min(0, b.vy);
          b.vx = b.vx * Math.max(0, 1 - 4.5 * dt) + tiltX * 160 * dt;
          b.angle += (sl * 0.42 - b.angle) * Math.min(1, 6 * dt);
        } else {
          const prevSub = (b.y + b.r - wy) / (b.r * 2);
          const sub = Math.max(0, Math.min(1, prevSub));
          b.vy += (gravity - (sub / b.density) * gravity) * dt;
          b.vx += tiltX * 280 * dt;
          const ldamp = sub > 0 ? 2.6 : 0.32;
          b.vx *= Math.max(0, 1 - ldamp * dt);
          b.vy *= Math.max(0, 1 - ldamp * dt);
          const pvy = b.vy;
          b.x += b.vx * dt; b.y += b.vy * dt;
          b.omega = (b.omega + (sl * 0.72 + (i - 1) * -0.08 - b.angle) * 8.5 * dt) * Math.max(0, 1 - 3.8 * dt);
          b.angle = Math.max(-0.78, Math.min(0.78, b.angle + b.omega * dt));
          if (prevSub < 0.08 && (b.y + b.r - wy) / (b.r * 2) >= 0.08 && pvy > 110) {
            splash(b.x, Math.min(420, pvy * 0.72), 9);
          }
        }
        b.x = Math.max(b.r + 14, Math.min(width - b.r - 14, b.x));
        if (b.y > height - b.r * 0.9 - 22) { b.y = height - b.r * 0.9 - 22; b.vy = -Math.abs(b.vy) * 0.35; }
      }

      for (let i = 0; i < bodies.length; i++) {
        for (let j = i + 1; j < bodies.length; j++) {
          const dx = bodies[j].x - bodies[i].x, dy = bodies[j].y - bodies[i].y;
          const dist = Math.max(0.001, Math.hypot(dx, dy));
          const minD = (bodies[i].r + bodies[j].r) * 0.94;
          if (dist < minD) {
            const nx = dx / dist, ny = dy / dist, ov = (minD - dist) * 0.5;
            if (dragIdx !== i) { bodies[i].x -= nx * ov; bodies[i].y -= ny * ov; }
            if (dragIdx !== j) { bodies[j].x += nx * ov; bodies[j].y += ny * ov; }
            const rv = (bodies[j].vx - bodies[i].vx) * nx + (bodies[j].vy - bodies[i].vy) * ny;
            if (rv < 0) {
              const imp = -rv * 0.65;
              bodies[i].vx -= nx * imp; bodies[i].vy -= ny * imp;
              bodies[j].vx += nx * imp; bodies[j].vy += ny * imp;
            }
          }
        }
      }

      if (!dragCard) {
        const wy = waterAtX(card.x), sl = slopeAtX(card.x);
        const sub = Math.max(0, Math.min(1, (card.y + card.h * 0.5 - wy) / card.h));
        card.vy += (gravity - (sub / card.density) * gravity) * dt;
        card.vx += tiltX * 220 * dt + Math.sin(time * 0.85) * 18 * dt;
        const ld = sub > 0 ? 3.2 : 0.4;
        card.vx *= Math.max(0, 1 - ld * dt); card.vy *= Math.max(0, 1 - ld * dt);
        card.x += card.vx * dt; card.y += card.vy * dt;
        card.omega = (card.omega + (sl * 0.5 - 0.06 + Math.sin(time * 1.1) * 0.04 - card.angle) * 7 * dt) * Math.max(0, 1 - 3.8 * dt);
        card.angle = Math.max(-0.65, Math.min(0.65, card.angle + card.omega * dt));
        card.x = Math.max(card.w * 0.5 + 18, Math.min(width - card.w * 0.5 - 18, card.x));
        if (card.y > height - card.h * 0.5 - 26) { card.y = height - card.h * 0.5 - 26; card.vy = -Math.abs(card.vy) * 0.3; }
      }

      for (const f of fish) {
        const fy = height * f.yFrac + Math.sin(time * 1.8 + f.phase) * 9;
        if (Math.hypot(f.x - ptrX, fy - ptrY) < 145) {
          f.dir = f.x >= ptrX ? 1 : -1;
          f.flee = ptrActive ? 210 : 130;
        } else f.flee *= Math.max(0, 1 - 2.6 * dt);
        f.x += f.dir * (f.speed + f.flee) * dt;
        if (f.x > width - 42) { f.x = width - 42; f.dir = -1; }
        else if (f.x < 42) { f.x = 42; f.dir = 1; }
      }

      if (Math.hypot(crab.x - ptrX, height - 24 - ptrY) < 105) {
        crab.dir = crab.x >= ptrX ? 1 : -1;
        crab.scurry = 105;
      } else crab.scurry *= Math.max(0, 1 - 2.4 * dt);
      crab.phase += dt * (7 + crab.scurry * 0.12);
      crab.x += crab.dir * (crab.speed + crab.scurry) * dt;
      if (crab.x > width * 0.68) { crab.x = width * 0.68; crab.dir = -1; }
      else if (crab.x < 48) { crab.x = 48; crab.dir = 1; }

      for (const b of bubbles) {
        b.y -= b.vy * dt; b.wobble += dt * 3; b.x += Math.sin(b.wobble) * 14 * dt;
        if (b.y < waterAtX(b.x) + 6) {
          b.y = height - (16 + Math.random() * 26);
          b.x = 24 + Math.random() * Math.max(48, width - 48);
        }
      }

      for (let i = droplets.length - 1; i >= 0; i--) {
        const d = droplets[i];
        d.vy += gravity * dt; d.x += d.vx * dt; d.y += d.vy * dt; d.life -= dt;
        if (d.life <= 0 || d.y >= height + 20) droplets.splice(i, 1);
      }

      if (winter) {
        for (const s of snow) {
          s.y += s.vy * dt;
          s.x += (s.vx + Math.sin(time * 1.4 + s.y * 0.02) * 20) * dt;
          if (s.y > height * 0.48) { s.y = -8; s.x = Math.random() * width; }
          if (s.x > width + 10) s.x = -8; else if (s.x < -10) s.x = width + 8;
        }
      }

      for (let i = shards.length - 1; i >= 0; i--) {
        const s = shards[i];
        const wy = waterAtX(s.x), sl = slopeAtX(s.x);
        const dep = Math.max(0, Math.min(1, (s.y + 10 - wy) / 26));
        s.vy += (gravity - (dep / s.density) * gravity) * dt;
        const ld = dep > 0 ? 2.9 : 0.25;
        s.vx *= Math.max(0, 1 - ld * dt); s.vy *= Math.max(0, 1 - ld * dt);
        s.x += s.vx * dt; s.y += s.vy * dt;
        s.omega = (s.omega + (sl * 0.85 - s.angle) * 4.5 * dt) * Math.max(0, 1 - 3.2 * dt);
        s.angle += s.omega * dt; s.melt -= dt * 0.075;
        if (s.melt <= 0.02) shards.splice(i, 1);
      }

      if (buoyEl) {
        const wy = waterAtX(width * 0.56), sl = slopeAtX(width * 0.56);
        const deg = Math.max(-11, Math.min(11, sl * 22));
        const top = Math.max(150, Math.min(height - 96, wy - 22));
        buoyEl.style.transform = `translate(-50%, ${top.toFixed(1)}px) rotate(${deg.toFixed(2)}deg)`;
      }
      if (frostEl) frostEl.style.opacity = freezeAlpha.toFixed(3);
      if (statusEl) {
        const nextText = !winter ? '' : shattered ? 'Ice shattered · waves unlocked' : iceStress > 0.01 ? `Cracking ice ${Math.min(99, Math.round(iceStress * 100))}% — keep shaking!` : 'Winter Edition · Shake or tap to break the ice';
        if (nextText !== lastStatusText) {
          statusEl.textContent = nextText;
          statusEl.setAttribute('data-visible', nextText ? 'true' : 'false');
          lastStatusText = nextText;
        }
      }

      render();
      requestAnimationFrame(step);
    }

    function traceWave(offsetY) {
      const stepX = width / (SPRING_COLS - 1);
      ctx.moveTo(0, waterY[0] + offsetY);
      for (let i = 0; i < SPRING_COLS - 1; i++) {
        const x0 = i * stepX, y0 = waterY[i] + offsetY;
        const x1 = (i + 1) * stepX, y1 = waterY[i + 1] + offsetY;
        ctx.quadraticCurveTo(x0, y0, (x0 + x1) * 0.5, (y0 + y1) * 0.5);
      }
      ctx.lineTo(width, waterY[SPRING_COLS - 1] + offsetY);
    }

    function render() {
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, width, height);

      const sky = ctx.createLinearGradient(0, 0, 0, height * WATER_RATIO + 40);
      sky.addColorStop(0, '#020508');
      sky.addColorStop(0.68, winter ? '#07131a' : '#071014');
      sky.addColorStop(1, winter ? '#102833' : '#0e2226');
      ctx.fillStyle = sky; ctx.fillRect(0, 0, width, height);

      const mist = ctx.createLinearGradient(0, 0, 0, height * WATER_RATIO);
      mist.addColorStop(0, 'rgba(148,210,200,0)');
      mist.addColorStop(0.7, 'rgba(148,210,200,0.04)');
      mist.addColorStop(1, 'rgba(186,230,224,0.11)');
      ctx.fillStyle = mist; ctx.fillRect(0, 0, width, height * WATER_RATIO + 20);

      // Back wave
      ctx.save(); ctx.beginPath(); ctx.moveTo(0, height);
      const stepX = width / (SPRING_COLS - 1);
      for (let i = 0; i < SPRING_COLS; i++) {
        const x = i * stepX;
        ctx.lineTo(x, waterY[i] - 11 + Math.sin(x * 0.016 - time * 1.9) * 5.5);
      }
      ctx.lineTo(width, height); ctx.closePath();
      const bg = ctx.createLinearGradient(0, height * 0.35, 0, height);
      bg.addColorStop(0, winter ? 'rgba(38,92,108,0.52)' : 'rgba(32,76,80,0.50)');
      bg.addColorStop(1, winter ? 'rgba(7,22,26,0.96)' : 'rgba(6,20,21,0.96)');
      ctx.fillStyle = bg; ctx.fill(); ctx.restore();

      // God rays
      ctx.save();
      for (let i = 0; i < 6; i++) {
        const tx = width * (0.08 + i * 0.165) + Math.sin(time * 0.42 + i) * 26;
        const ty = waterAtX(Math.max(0, Math.min(width, tx)));
        const bx = tx + 65 + Math.cos(time * 0.32 + i * 0.7) * 30;
        const ray = ctx.createLinearGradient(tx, ty, bx, height * 0.95);
        ray.addColorStop(0, winter ? 'rgba(210,240,250,0.14)' : 'rgba(185,225,216,0.16)');
        ray.addColorStop(0.7, winter ? 'rgba(125,211,228,0.05)' : 'rgba(94,175,165,0.05)');
        ray.addColorStop(1, 'rgba(15,50,50,0)');
        ctx.fillStyle = ray; ctx.beginPath();
        ctx.moveTo(tx - (16 + i * 3.5), ty); ctx.lineTo(tx + (16 + i * 3.5), ty);
        ctx.lineTo(bx + (74 + i * 12), height * 0.96); ctx.lineTo(bx - (74 + i * 12), height * 0.96);
        ctx.closePath(); ctx.fill();
      }
      ctx.restore();

      // Kelp clusters
      ctx.save(); ctx.lineCap = 'round';
      [[0.04, 130, 9], [0.075, 165, 10.5], [0.11, 118, 8], [0.16, 95, 7],
       [0.74, 110, 7.5], [0.84, 145, 9.5], [0.90, 178, 11], [0.95, 135, 8.5]].forEach(([f, bh, lw], idx) => {
        const x0 = width * f, s1 = Math.sin(time * 1.45 + idx * 1.1) * 19, s2 = Math.cos(time * 1.9 + idx * 0.8) * 12;
        ctx.strokeStyle = idx % 2 === 0 ? 'rgba(32,102,74,0.68)' : 'rgba(48,132,92,0.56)';
        ctx.lineWidth = lw; ctx.beginPath();
        ctx.moveTo(x0, height - 18);
        ctx.quadraticCurveTo(x0 + s1 * 0.65, height - 18 - bh * 0.52, x0 + s1 + s2 * 0.4, height - 18 - bh);
        ctx.stroke();
      });
      ctx.restore();

      // Drifting Card
      ctx.save(); ctx.translate(card.x, card.y); ctx.rotate(card.angle);
      const hw = card.w * 0.5, hh = card.h * 0.5;
      const cg = ctx.createLinearGradient(0, -hh, 0, hh);
      cg.addColorStop(0, 'rgba(22,46,56,0.72)'); cg.addColorStop(1, 'rgba(9,24,30,0.86)');
      ctx.fillStyle = cg; ctx.fillRect(-hw, -hh, card.w, card.h);
      const ag = ctx.createLinearGradient(-hw + 8, -hh + 8, hw - 8, hh * 0.35);
      ag.addColorStop(0, 'rgba(56,189,248,0.36)'); ag.addColorStop(0.55, 'rgba(251,146,60,0.38)'); ag.addColorStop(1, 'rgba(15,23,42,0.48)');
      ctx.fillStyle = ag; ctx.fillRect(-hw + 8, -hh + 8, card.w - 16, card.h * 0.48);
      ctx.lineWidth = 1.6; ctx.strokeStyle = 'rgba(186,230,238,0.42)'; ctx.strokeRect(-hw, -hh, card.w, card.h);
      ctx.font = "700 10px 'Inter', system-ui, sans-serif"; ctx.textAlign = 'left'; ctx.textBaseline = 'middle';
      ctx.fillStyle = 'rgba(241,245,249,0.88)'; ctx.fillText('FastMojo Studio Kit', -hw + 10, hh - 22);
      ctx.font = "500 8px 'Inter', system-ui, sans-serif"; ctx.fillStyle = 'rgba(148,210,216,0.78)';
      ctx.fillText('Local Offline Engine', -hw + 10, hh - 10);
      ctx.restore();

      // Fish
      const palette = {
        blue: ['#2563eb', '#1e3a8a', '#facc15', true],
        clown: ['#ea580c', '#ffffff', '#fb923c', true],
        chromis: ['#38bdf8', '#bae6fd', '#0ea5e9', false],
        coral: ['#fb7185', '#ffe4e6', '#f43f5e', false],
        gold: ['#eab308', '#fef08a', '#ca8a04', false],
      };
      for (const f of fish) {
        const y = height * f.yFrac + Math.sin(time * 1.8 + f.phase) * 9;
        const wag = Math.sin(time * (8 + f.flee * 0.08) + f.phase) * 0.35;
        const [bc, ac, tc, stripe] = palette[f.kind];
        ctx.save(); ctx.translate(f.x, y); ctx.scale(f.dir * f.scale, f.scale);
        ctx.save(); ctx.translate(-14, 0); ctx.rotate(wag);
        ctx.fillStyle = tc; ctx.beginPath(); ctx.moveTo(0, 0); ctx.lineTo(-12, -8); ctx.lineTo(-9.5, 0); ctx.lineTo(-12, 8); ctx.closePath(); ctx.fill();
        ctx.restore();
        ctx.fillStyle = bc; ctx.beginPath(); ctx.moveTo(-5, -7); ctx.lineTo(2, -13); ctx.lineTo(8, -6.5); ctx.closePath(); ctx.fill();
        ctx.beginPath(); ctx.ellipse(0, 0, 16.5, 9.5, 0, 0, Math.PI * 2); ctx.fill();
        if (stripe) { ctx.strokeStyle = ac; ctx.lineWidth = 3; ctx.beginPath(); ctx.moveTo(1, -7.5); ctx.quadraticCurveTo(-2, 0, 1, 7.5); ctx.stroke(); }
        ctx.fillStyle = '#fff'; ctx.beginPath(); ctx.arc(9.5, -2, 2.6, 0, Math.PI * 2); ctx.fill();
        ctx.fillStyle = '#0f172a'; ctx.beginPath(); ctx.arc(10.2, -2, 1.25, 0, Math.PI * 2); ctx.fill();
        ctx.restore();
      }

      // 10-step 3D-extruded 4·0·4 blocks
      for (const b of bodies) {
        const px = Math.round(b.r * 2.35);
        ctx.save(); ctx.translate(b.x, b.y); ctx.rotate(b.angle);
        ctx.font = `800 ${px}px 'Inter', system-ui, sans-serif`;
        ctx.textAlign = 'center'; ctx.textBaseline = 'middle';
        for (let st = 10; st >= 1; st--) {
          ctx.fillStyle = st > 5 ? 'rgba(24,56,62,0.92)' : 'rgba(66,108,114,0.95)';
          ctx.fillText(b.label, st * 1.15, st * 1.35);
        }
        const g = ctx.createLinearGradient(0, -b.r, 0, b.r);
        if (winter) { g.addColorStop(0, '#ffffff'); g.addColorStop(0.5, '#dbeafe'); g.addColorStop(1, '#93c5fd'); }
        else { g.addColorStop(0, '#f8fafc'); g.addColorStop(0.45, '#dce8ea'); g.addColorStop(1, '#8eb2b8'); }
        ctx.fillStyle = g; ctx.fillText(b.label, 0, 0);
        ctx.lineWidth = 2.2; ctx.strokeStyle = 'rgba(255,255,255,0.78)'; ctx.strokeText(b.label, 0, 0);
        ctx.restore();
      }

      // Front Wave + Glassy Meniscus Ribbon
      ctx.save(); ctx.beginPath(); ctx.moveTo(0, height); traceWave(0); ctx.lineTo(width, height); ctx.closePath();
      const fg = ctx.createLinearGradient(0, height * WATER_RATIO - 10, 0, height);
      fg.addColorStop(0, winter ? 'rgba(148,210,224,0.34)' : 'rgba(130,195,188,0.32)');
      fg.addColorStop(0.36, winter ? 'rgba(32,94,112,0.42)' : 'rgba(28,76,78,0.44)');
      fg.addColorStop(1, 'rgba(6,22,22,0.76)');
      ctx.fillStyle = fg; ctx.fill(); ctx.restore();

      ctx.save(); ctx.beginPath(); traceWave(-3.5);
      for (let i = SPRING_COLS - 1; i >= 0; i--) ctx.lineTo(i * stepX, waterY[i] + 5.5);
      ctx.closePath();
      ctx.fillStyle = winter ? 'rgba(224,244,255,0.45)' : 'rgba(208,234,228,0.40)';
      ctx.fill();
      ctx.beginPath(); traceWave(-3.0); ctx.lineWidth = 2.4; ctx.strokeStyle = 'rgba(240,253,250,0.85)'; ctx.stroke();
      ctx.restore();

      // Seabed sand hills, caustics, pebbles
      ctx.save(); ctx.beginPath(); ctx.moveTo(0, height); ctx.lineTo(0, height - 22);
      ctx.quadraticCurveTo(width * 0.16, height - 40, width * 0.34, height - 22);
      ctx.quadraticCurveTo(width * 0.62, height - 10, width * 0.84, height - 28);
      ctx.quadraticCurveTo(width * 0.94, height - 34, width, height - 22);
      ctx.lineTo(width, height); ctx.closePath();
      const fl = ctx.createLinearGradient(0, height - 40, 0, height);
      fl.addColorStop(0, '#474434'); fl.addColorStop(0.55, '#23251d'); fl.addColorStop(1, '#0b100e');
      ctx.fillStyle = fl; ctx.fill();
      ctx.lineWidth = 1.6; ctx.strokeStyle = 'rgba(167,224,212,0.16)';
      for (let k = 0; k < 4; k++) {
        const fx = width * (0.12 + k * 0.22) + Math.sin(time * 1.1 + k) * 18;
        ctx.beginPath(); ctx.ellipse(fx, height - 18, 38, 4.5, 0, 0, Math.PI * 2); ctx.stroke();
      }
      for (const p of pebbles) {
        ctx.fillStyle = p.s; ctx.beginPath(); ctx.ellipse(width * p.x, height - 14, p.rx, p.ry, 0, 0, Math.PI * 2); ctx.fill();
      }
      ctx.restore();

      // Crab
      ctx.save(); ctx.translate(crab.x, height - 26);
      ctx.fillStyle = 'rgba(4,10,12,0.45)'; ctx.beginPath(); ctx.ellipse(0, 11, 20, 5, 0, 0, Math.PI * 2); ctx.fill();
      const legS = Math.sin(crab.phase) * 4;
      ctx.strokeStyle = '#c2410c'; ctx.lineWidth = 3; ctx.lineCap = 'round';
      for (const s of [-1, 1]) {
        for (let l = 0; l < 3; l++) {
          const sx = s * (9 + l * 5), st = l % 2 === 0 ? legS : -legS;
          ctx.beginPath(); ctx.moveTo(sx, 2); ctx.lineTo(sx + s * 7.5, 7.5 + st * 0.35); ctx.lineTo(sx + s * 11, 12.5 + st * 0.6); ctx.stroke();
        }
      }
      const pinch = Math.abs(Math.sin(time * 4.2)) * 3.5;
      for (const s of [-1, 1]) {
        ctx.strokeStyle = '#ea580c'; ctx.lineWidth = 3.4;
        ctx.beginPath(); ctx.moveTo(s * 12, -4); ctx.lineTo(s * 21, -12 - pinch * 0.4); ctx.stroke();
        ctx.fillStyle = '#f97316'; ctx.beginPath(); ctx.arc(s * 22.5, -14 - pinch * 0.4, 5.2, 0, Math.PI * 2); ctx.fill();
      }
      const sg = ctx.createLinearGradient(0, -10, 0, 10);
      sg.addColorStop(0, '#fb923c'); sg.addColorStop(1, '#c2410c');
      ctx.fillStyle = sg; ctx.beginPath(); ctx.ellipse(0, 0, 16.5, 10, 0, 0, Math.PI * 2); ctx.fill();
      for (const s of [-1, 1]) {
        ctx.fillStyle = '#fff'; ctx.beginPath(); ctx.arc(s * 5.5, -10.5, 2.7, 0, Math.PI * 2); ctx.fill();
        ctx.fillStyle = '#0f172a'; ctx.beginPath(); ctx.arc(s * 5.5, -10.5, 1.2, 0, Math.PI * 2); ctx.fill();
      }
      ctx.restore();

      // Bubbles
      ctx.save();
      for (const b of bubbles) {
        ctx.strokeStyle = 'rgba(208,240,236,0.45)'; ctx.lineWidth = 1.2;
        ctx.beginPath(); ctx.arc(b.x, b.y, b.r, 0, Math.PI * 2); ctx.stroke();
        ctx.fillStyle = 'rgba(255,255,255,0.36)';
        ctx.beginPath(); ctx.arc(b.x - b.r * 0.3, b.y - b.r * 0.3, b.r * 0.28, 0, Math.PI * 2); ctx.fill();
      }
      ctx.restore();

      // Winter Slab + Icicles + Cracks + Edge Cracks
      if (winter && !shattered && freezeAlpha > 0.03) {
        ctx.save(); ctx.globalAlpha = freezeAlpha;
        ctx.beginPath(); traceWave(-10);
        for (let i = SPRING_COLS - 1; i >= 0; i--) ctx.lineTo(i * stepX, waterY[i] + 22);
        ctx.closePath();
        const ig = ctx.createLinearGradient(0, height * WATER_RATIO - 14, 0, height * WATER_RATIO + 28);
        ig.addColorStop(0, 'rgba(244,250,255,0.90)'); ig.addColorStop(0.45, 'rgba(186,224,244,0.72)'); ig.addColorStop(1, 'rgba(115,185,212,0.54)');
        ctx.fillStyle = ig; ctx.fill();
        ctx.lineWidth = 2.2; ctx.strokeStyle = 'rgba(255,255,255,0.92)'; ctx.stroke();
        ctx.fillStyle = 'rgba(224,244,255,0.45)';
        for (let i = 4; i < SPRING_COLS - 4; i += 6) {
          const ix = i * stepX, iy = waterY[i] + 20, ih = 8 + ((i * 7) % 16);
          ctx.beginPath(); ctx.moveTo(ix - 5, iy); ctx.lineTo(ix, iy + ih); ctx.lineTo(ix + 5, iy); ctx.closePath(); ctx.fill();
        }
        ctx.lineCap = 'round';
        for (const c of cracks) {
          if (iceStress >= c.t) {
            ctx.strokeStyle = 'rgba(255,255,255,0.96)'; ctx.lineWidth = c.w;
            ctx.beginPath(); ctx.moveTo(c.x1, c.y1); ctx.lineTo(c.x2, c.y2); ctx.stroke();
          }
        }
        ctx.restore();
      }
      if (winter && freezeAlpha > 0.1 && (iceStress > 0.05 || shattered)) {
        const sv = shattered ? 1 : iceStress;
        ctx.save(); ctx.globalAlpha = Math.max(0.45, freezeAlpha); ctx.lineCap = 'round';
        for (const c of edgeCracks) {
          if (sv >= c.t) {
            ctx.strokeStyle = 'rgba(232,248,255,0.72)'; ctx.lineWidth = c.w;
            ctx.beginPath(); ctx.moveTo(c.x1 * width, c.y1 * height); ctx.lineTo(c.x2 * width, c.y2 * height); ctx.stroke();
          }
        }
        ctx.restore();
      }

      // Shards & droplets & snow
      for (const s of shards) {
        ctx.save(); ctx.translate(s.x, s.y); ctx.rotate(s.angle);
        ctx.globalAlpha = Math.max(0, Math.min(0.94, s.melt));
        ctx.beginPath(); s.pts.forEach((p, idx) => (idx === 0 ? ctx.moveTo(p[0] + 2.5, p[1] + 3.5) : ctx.lineTo(p[0] + 2.5, p[1] + 3.5)));
        ctx.closePath(); ctx.fillStyle = 'rgba(105,165,195,0.65)'; ctx.fill();
        ctx.beginPath(); s.pts.forEach((p, idx) => (idx === 0 ? ctx.moveTo(p[0], p[1]) : ctx.lineTo(p[0], p[1])));
        ctx.closePath(); ctx.fillStyle = 'rgba(232,246,255,0.86)'; ctx.fill();
        ctx.lineWidth = 1.5; ctx.strokeStyle = 'rgba(255,255,255,0.96)'; ctx.stroke();
        ctx.restore();
      }
      ctx.save();
      for (const d of droplets) {
        ctx.globalAlpha = Math.max(0, Math.min(0.92, d.life * 1.1));
        ctx.fillStyle = d.icy ? '#f0f9ff' : '#d8f0ec';
        ctx.beginPath(); ctx.arc(d.x, d.y, d.r, 0, Math.PI * 2); ctx.fill();
      }
      if (winter) {
        ctx.fillStyle = '#f8fafc';
        for (const s of snow) {
          ctx.globalAlpha = s.alpha; ctx.beginPath(); ctx.arc(s.x, s.y, s.r, 0, Math.PI * 2); ctx.fill();
        }
      }
      ctx.restore();
    }

    canvas.addEventListener('pointerdown', (e) => {
      const rect = canvas.getBoundingClientRect();
      const x = e.clientX - rect.left, y = e.clientY - rect.top;
      ptrX = x; ptrY = y; ptrActive = true; ptrDown = true; dragVx = 0; dragVy = 0; dragCard = false;
      let hit = -1, bestD = Infinity;
      bodies.forEach((b, i) => {
        const d = Math.hypot(b.x - x, b.y - y);
        if (d <= b.r * 1.18 && d < bestD) { bestD = d; hit = i; }
      });
      if (hit >= 0) { dragIdx = hit; return; }
      if (Math.abs(x - card.x) <= card.w * 0.55 && Math.abs(y - card.y) <= card.h * 0.58) {
        dragCard = true; return;
      }
      if (winter && !shattered && y >= waterAtX(x) - 42) applyIceStress(x, 0.34);
      else splash(x, 420, 14);
    });

    canvas.addEventListener('pointermove', (e) => {
      const rect = canvas.getBoundingClientRect();
      const x = e.clientX - rect.left, y = e.clientY - rect.top;
      const dx = x - ptrX, dy = y - ptrY;
      ptrX = x; ptrY = y;
      if (ptrDown || (e.buttons || 0) > 0) {
        ptrActive = true;
        dragVx = Math.max(-860, Math.min(860, dx * 44));
        dragVy = Math.max(-860, Math.min(860, dy * 44));
        if (dragIdx >= 0) {
          const b = bodies[dragIdx];
          b.x = Math.max(b.r + 10, Math.min(width - b.r - 10, x));
          b.y = Math.max(b.r + 10, Math.min(height - b.r - 28, y));
          b.vx = dragVx; b.vy = dragVy; return;
        }
        if (dragCard) {
          card.x = Math.max(card.w * 0.5 + 10, Math.min(width - card.w * 0.5 - 10, x));
          card.y = Math.max(card.h * 0.5 + 10, Math.min(height - card.h * 0.5 - 24, y));
          card.vx = dragVx; card.vy = dragVy; return;
        }
        if (Math.abs(y - waterAtX(x)) < 80 && Math.abs(dx) + Math.abs(dy) > 3) {
          if (winter && !shattered) {
            if (Math.abs(dx) + Math.abs(dy) > 14) applyIceStress(x, 0.08);
          } else splash(x, Math.max(-260, Math.min(280, dy * 14 + Math.abs(dx) * 6)), 3);
        }
      }
    });

    const releasePointer = () => {
      if (dragIdx >= 0) {
        const b = bodies[dragIdx];
        b.vx = dragVx; b.vy = dragVy;
        b.omega = Math.max(-3.5, Math.min(3.5, dragVx * 0.009));
        dragIdx = -1; playSplash(0.85);
      }
      if (dragCard) {
        dragCard = false; card.vx = dragVx; card.vy = dragVy;
        card.omega = Math.max(-2.8, Math.min(2.8, dragVx * 0.007));
        playSplash(0.65);
      }
      ptrActive = false; ptrDown = false;
    };
    canvas.addEventListener('pointerup', releasePointer);
    canvas.addEventListener('pointercancel', releasePointer);
    canvas.addEventListener('pointerleave', releasePointer);

    window.addEventListener('resize', resize);
    window.addEventListener('devicemotion', (e) => {
      const acc = e.acceleration || e.accelerationIncludingGravity;
      if (!acc) return;
      const ax = acc.x || 0, ay = acc.y || 0;
      if (!hasAcc) { lastAccX = ax; lastAccY = ay; hasAcc = true; return; }
      const jx = ax - lastAccX, jy = ay - lastAccY;
      lastAccX = ax; lastAccY = ay;
      if (Math.hypot(jx, jy) > 6.0) {
        triggerShake(Math.max(-440, Math.min(440, jx * 34)), Math.max(-320, Math.min(320, jy * 28)));
      }
    });
    window.addEventListener('deviceorientation', (e) => {
      if (typeof e.gamma === 'number') targetTiltX = Math.max(-0.6, Math.min(0.6, e.gamma / 40));
    });

    resize();
    spawnBodies();
    seedEdgeCracks();
    requestAnimationFrame(step);

    return {
      setWinter(on) {
        winter = !!on;
        if (winter) this.resetIce();
        else { iceStress = 0; shattered = false; cracks.length = 0; }
      },
      resetIce() {
        iceStress = 0; shattered = false; cracks.length = 0; shards = [];
        seedEdgeCracks();
        for (let i = 0; i < SPRING_COLS; i++) waterVy[i] *= 0.12;
        playCrack(false);
      },
      shake() {
        triggerShake(Math.sin(time) >= 0 ? 340 : -340, 280);
      },
      setSound(on) {
        soundEnabled = !!on;
        if (soundEnabled) { ensureAudio(); playSplash(0.7); }
      },
      requestTilt(btn) {
        if (window.DeviceMotionEvent && typeof DeviceMotionEvent.requestPermission === 'function') {
          DeviceMotionEvent.requestPermission()
            .then((res) => { if (btn) btn.textContent = res === 'granted' ? 'Motion On' : (window.isSecureContext ? 'Blocked' : 'Needs HTTPS'); })
            .catch(() => { if (btn) btn.textContent = window.isSecureContext ? 'Blocked' : 'Needs HTTPS'; });
        } else if (btn) {
          btn.textContent = window.isSecureContext ? 'Tilt Ready' : 'Needs HTTPS';
        }
      },
    };
  };
})();
