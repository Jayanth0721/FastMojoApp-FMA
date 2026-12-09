(function () {
  const SPRING_COLS = 96;
  const WATER_RATIO = 0.35;
  const DT_MIN = 0.001;
  const DT_MAX = 0.033;

  window.initLostAtSea = function (canvasId, opts) {
    const canvas = document.getElementById(canvasId);
    if (!canvas) return null;
    const ctx = canvas.getContext('2d');
    if (!ctx) return null;

    const config = opts || {};
    let digits = (config.digits || '503').slice(0, 3).padEnd(3, '3').split('');
    const buoyEl = document.getElementById('lost-sea-home-buoy');
    const frostEl = document.getElementById('lost-sea-frost-overlay');
    const statusEl = document.getElementById('lost-sea-ice-status');

    let width = 960;
    let height = 600;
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
    let dragIdx = -1;
    let ptrX = 0;
    let ptrY = 0;
    let ptrActive = false;
    let ptrDown = false;
    let dragVx = 0;
    let dragVy = 0;

    const bubbles = Array.from({ length: 26 }, () => ({
      x: 40 + Math.random() * 880,
      y: 260 + Math.random() * 340,
      r: 1.8 + Math.random() * 3.4,
      vy: 18 + Math.random() * 26,
      wobble: Math.random() * Math.PI * 2,
    }));

    const snow = Array.from({ length: 58 }, () => ({
      x: Math.random() * 1400,
      y: Math.random() * 400,
      vy: 22 + Math.random() * 34,
      vx: -12 + Math.random() * 24,
      r: 1.2 + Math.random() * 2.1,
      alpha: 0.35 + Math.random() * 0.5,
    }));

    const fish = [
      { x: 160, yFrac: 0.56, dir: 1, speed: 52, scale: 1.0, phase: 0.2, body: '#fb7185', fin: '#fda4af', flee: 0 },
      { x: 420, yFrac: 0.72, dir: -1, speed: 62, scale: 0.85, phase: 2.1, body: '#38bdf8', fin: '#bae6fd', flee: 0 },
      { x: 680, yFrac: 0.64, dir: 1, speed: 46, scale: 0.92, phase: 4.3, body: '#fbbf24', fin: '#fde68a', flee: 0 },
    ];

    const crab = { x: 240, dir: 1, speed: 28, phase: 0, scurry: 0 };
    const droplets = [];
    const cracks = [];
    let shards = [];

    let winter = false;
    let freezeAlpha = 0;
    let iceStress = 0;
    let shattered = false;

    let soundEnabled = false;
    let audioCtx = null;
    let lastSplashMs = 0;
    let lastCrackMs = 0;

    function ensureAudio() {
      if (!soundEnabled) return;
      if (!audioCtx && (window.AudioContext || window.webkitAudioContext)) {
        const AC = window.AudioContext || window.webkitAudioContext;
        audioCtx = new AC();
      }
      if (audioCtx && audioCtx.state === 'suspended') {
        audioCtx.resume().catch(() => {});
      }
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
      osc.connect(gain);
      gain.connect(audioCtx.destination);
      osc.start();
      osc.stop(now + dur + 0.02);
    }

    function playSplash(intensity) {
      const now = Date.now();
      if (!soundEnabled || now - lastSplashMs < 85) return;
      lastSplashMs = now;
      ensureAudio();
      const c = Math.max(0.2, Math.min(1.5, intensity));
      playTone('sine', 220 + c * 160, 95, 0.18, 0.045 * c);
      playTone('triangle', 480 + c * 220, 190, 0.11, 0.02 * c);
    }

    function playCrack(isShatter) {
      const now = Date.now();
      if (!soundEnabled || (!isShatter && now - lastCrackMs < 100)) return;
      lastCrackMs = now;
      ensureAudio();
      if (isShatter) {
        playTone('triangle', 1420, 260, 0.28, 0.09);
        playTone('sine', 2050, 420, 0.22, 0.06);
        playTone('triangle', 680, 140, 0.34, 0.07);
      } else {
        playTone('triangle', 1180, 520, 0.09, 0.045);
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
      for (const b of bodies) {
        b.r = Math.max(30, Math.min(56, Math.min(width, height) * 0.088));
        b.x = Math.max(b.r + 14, Math.min(width - b.r - 14, b.x));
      }
    }

    function spawnBodies() {
      const r = Math.max(30, Math.min(56, Math.min(width, height) * 0.088));
      const gap = Math.min(width * 0.19, 126);
      const cx = width * 0.5;
      const wy = height * WATER_RATIO - 16;
      bodies.length = 0;
      bodies.push(
        { label: digits[0], x: cx - gap, y: wy - 20, vx: 0, vy: 0, angle: -0.06, omega: 0, r, density: 0.56 },
        { label: digits[1], x: cx, y: wy - 28, vx: 0, vy: 0, angle: 0.02, omega: 0, r, density: 0.54 },
        { label: digits[2], x: cx + gap, y: wy - 18, vx: 0, vy: 0, angle: 0.06, omega: 0, r, density: 0.56 }
      );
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
      const col = Math.max(1, Math.min(SPRING_COLS - 2, Math.round((x / width) * (SPRING_COLS - 1))));
      const damp = winter && !shattered ? 0.14 : 1.0;
      waterVy[col] += impulse * damp;
      waterVy[col - 1] += impulse * 0.55 * damp;
      waterVy[col + 1] += impulse * 0.55 * damp;
      const wy = waterY[col];
      for (let i = 0; i < count; i++) {
        droplets.push({
          x: x + (Math.random() - 0.5) * 36,
          y: wy - 4,
          vx: (Math.random() - 0.5) * 250,
          vy: -(70 + Math.random() * 150) * Math.min(1.5, 0.4 + Math.abs(impulse) / 560),
          r: 1.6 + Math.random() * 2.2,
          life: 0.55 + Math.random() * 0.5,
          icy: winter && !shattered,
        });
      }
      if (Math.abs(impulse) > 140) playSplash(Math.abs(impulse) / 360);
    }

    function applyIceStress(impactX, delta) {
      if (!winter || shattered) return;
      iceStress = Math.min(1.0, iceStress + delta);
      const sy = waterAtX(impactX);
      const baseT = Math.max(0.02, iceStress - delta * 0.7);
      const rays = 3 + Math.floor(Math.random() * 3);
      for (let i = 0; i < rays; i++) {
        const ang = (Math.random() - 0.5) * Math.PI * 1.7;
        const len = 24 + Math.random() * 64;
        const mx = impactX + Math.cos(ang) * len * 0.5 + (Math.random() - 0.5) * 16;
        const my = sy + Math.max(-10, Math.min(24, Math.sin(ang) * 14)) + (Math.random() - 0.5) * 8;
        const ex = mx + Math.cos(ang) * len * 0.55 + (Math.random() - 0.5) * 20;
        const ey = my + Math.max(-12, Math.min(28, Math.sin(ang) * 16));
        cracks.push({ x1: impactX, y1: sy, x2: mx, y2: my, t: baseT });
        cracks.push({ x1: mx, y1: my, x2: ex, y2: ey, t: Math.min(0.96, baseT + 0.08) });
      }
      for (let i = 0; i < 5; i++) {
        droplets.push({
          x: impactX + (Math.random() - 0.5) * 24,
          y: sy - 2,
          vx: (Math.random() - 0.5) * 180,
          vy: -(60 + Math.random() * 90),
          r: 1.5 + Math.random() * 1.5,
          life: 0.65,
          icy: true,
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
      const count = 14;
      const segW = width / count;
      for (let i = 0; i < count; i++) {
        const sx = (i + 0.5) * segW + (Math.random() - 0.5) * 20;
        const sy = waterAtX(sx);
        const hw = segW * (0.36 + Math.random() * 0.2);
        const hh = 8 + Math.random() * 7;
        const dir = sx >= centerX ? 1 : -1;
        shards.push({
          x: sx,
          y: sy,
          vx: dir * (35 + Math.random() * 95) + (Math.random() - 0.5) * 60,
          vy: -(55 + Math.random() * 140),
          angle: (Math.random() - 0.5) * 0.7,
          omega: (Math.random() - 0.5) * 7.6,
          pts: [
            [-hw, -hh * (0.6 + Math.random() * 0.5)],
            [hw * 0.4, -hh * (0.8 + Math.random() * 0.4)],
            [hw, hh * (0.5 + Math.random() * 0.5)],
            [-hw * 0.35, hh * (0.8 + Math.random() * 0.4)],
          ],
          melt: 1.0,
          density: 0.62 + Math.random() * 0.16,
        });
      }
      for (let i = 1; i < SPRING_COLS - 1; i++) {
        const x = (i / (SPRING_COLS - 1)) * width;
        const dist = Math.min(1, Math.abs(x - centerX) / width);
        waterVy[i] += 360 * (1 - dist * 0.65);
      }
      for (let i = 0; i < 24; i++) {
        const sx = centerX + (Math.random() - 0.5) * width * 0.7;
        droplets.push({
          x: sx,
          y: waterAtX(Math.max(0, Math.min(width, sx))) - 4,
          vx: (Math.random() - 0.5) * 440,
          vy: -(120 + Math.random() * 190),
          r: 2 + Math.random() * 2.5,
          life: 0.6 + Math.random() * 0.55,
          icy: true,
        });
      }
    }

    function triggerShake(lat, vert) {
      const sign = lat >= 0 ? 1 : -1;
      const scale = winter && !shattered ? 0.16 : 1.0;
      for (let i = 1; i < SPRING_COLS - 1; i++) {
        const norm = i / (SPRING_COLS - 1) - 0.5;
        waterVy[i] += (norm * lat * 2.1 + sign * vert * 0.45) * scale;
      }
      const bx = lat * 0.72;
      const by = -Math.abs(vert) * 0.45;
      for (const b of bodies) {
        b.vx += bx;
        b.vy += by;
        b.omega += Math.max(-1.8, Math.min(1.8, bx * 0.008));
      }
      for (let i = 0; i < 8; i++) {
        const x = width * (0.12 + Math.random() * 0.76);
        droplets.push({
          x,
          y: waterAtX(x) - 6,
          vx: (Math.random() - 0.5) * 280 + bx * 0.4,
          vy: -(90 + Math.random() * 140),
          r: 1.8 + Math.random() * 1.8,
          life: 0.5 + Math.random() * 0.45,
          icy: winter,
        });
      }
      if (winter && !shattered) applyIceStress(width * (0.2 + Math.random() * 0.6), 0.28);
      else playSplash(0.95);
    }

    function step(ts) {
      const rawDt = lastTs > 0 ? (ts - lastTs) * 0.001 : 0.016;
      lastTs = ts;
      const dt = Math.max(DT_MIN, Math.min(DT_MAX, rawDt));
      time += dt;

      // Desktop window motion tracking via screenX / screenY
      const sx = typeof window.screenX === 'number' ? window.screenX : lastSX;
      const sy = typeof window.screenY === 'number' ? window.screenY : lastSY;
      const wdx = sx - lastSX;
      const wdy = sy - lastSY;
      lastSX = sx;
      lastSY = sy;
      if (settledFrames < 4) {
        settledFrames += 1;
        if (settledFrames === 2) resize();
      } else if (Math.abs(wdx) <= 360 && Math.abs(wdy) <= 360) {
        const vx = wdx / dt;
        const vy = wdy / dt;
        const ax = (vx - lastWinVx) / dt;
        const ay = (vy - lastWinVy) / dt;
        lastWinVx = vx;
        lastWinVy = vy;
        const speed = Math.hypot(wdx, wdy);
        if (speed > 2.2) {
          const lat = Math.max(-320, Math.min(320, -wdx * 14 - ax * 0.035));
          const vert = Math.max(-210, Math.min(210, -wdy * 8 - ay * 0.025));
          const scale = winter && !shattered ? 0.14 : 1.0;
          for (let i = 1; i < SPRING_COLS - 1; i++) {
            const norm = i / (SPRING_COLS - 1) - 0.5;
            waterVy[i] += (norm * lat + vert * 0.28) * scale * dt * 22;
          }
          for (let bi = 0; bi < bodies.length; bi++) {
            if (dragIdx !== bi) {
              bodies[bi].vx += Math.max(-180, Math.min(180, -wdx * 5.2));
              bodies[bi].vy += Math.max(-140, Math.min(140, -wdy * 3.8));
            }
          }
          if (winter && !shattered && speed > 10.5) {
            applyIceStress(width * (0.18 + Math.random() * 0.64), Math.max(0.05, Math.min(0.24, speed * 0.011)));
          }
        }
      }

      tiltX += (targetTiltX - tiltX) * (1 - Math.exp(-8 * dt));
      const targetFreeze = winter && !shattered ? 1 : 0;
      freezeAlpha += (targetFreeze - freezeAlpha) * (1 - Math.exp(-5 * dt));

      const subDt = dt * 0.5;
      const stiff = winter && !shattered ? 240 : 112;
      const damp = winter && !shattered ? 7.5 : 2.1;
      const spread = winter && !shattered ? 0.10 : 0.24;
      for (let s = 0; s < 2; s++) {
        for (let i = 0; i < SPRING_COLS; i++) {
          const frac = i / (SPRING_COLS - 1);
          const swell = Math.sin(frac * 5.4 + time * 1.45) * 4.5 + Math.cos(frac * 10.5 - time * 2.1) * 2.2;
          const target = height * WATER_RATIO + tiltX * (frac - 0.5) * height * 0.24 + (winter && !shattered ? swell * 0.15 : swell);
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

      const gravity = 760;
      for (let i = 0; i < bodies.length; i++) {
        if (dragIdx === i) continue;
        const b = bodies[i];
        const wy = waterAtX(b.x);
        const sl = slopeAtX(b.x);
        if (winter && !shattered && b.y + b.r * 0.45 >= wy) {
          b.y = Math.min(b.y, wy - b.r * 0.18);
          b.vy = Math.min(0, b.vy);
          b.vx = b.vx * Math.max(0, 1 - 4.2 * dt) + tiltX * 160 * dt;
          b.angle += (sl * 0.35 - b.angle) * Math.min(1, 6 * dt);
        } else {
          const prevSub = (b.y + b.r - wy) / (b.r * 2);
          const sub = Math.max(0, Math.min(1, prevSub));
          b.vy += (gravity - (sub / b.density) * gravity) * dt;
          b.vx += tiltX * 260 * dt;
          const ldamp = sub > 0 ? 2.8 : 0.35;
          b.vx *= Math.max(0, 1 - ldamp * dt);
          b.vy *= Math.max(0, 1 - ldamp * dt);
          const pvy = b.vy;
          b.x += b.vx * dt;
          b.y += b.vy * dt;
          b.omega = (b.omega + (sl * 0.68 - b.angle) * 9 * dt) * Math.max(0, 1 - 4 * dt);
          b.angle = Math.max(-0.65, Math.min(0.65, b.angle + b.omega * dt));
          if (prevSub < 0.08 && (b.y + b.r - wy) / (b.r * 2) >= 0.08 && pvy > 110) {
            splash(b.x, Math.min(380, pvy * 0.65), 7);
          }
        }
        b.x = Math.max(b.r + 14, Math.min(width - b.r - 14, b.x));
        if (b.y > height - b.r - 24) {
          b.y = height - b.r - 24;
          b.vy = -Math.abs(b.vy) * 0.35;
        }
      }

      for (let i = 0; i < bodies.length; i++) {
        for (let j = i + 1; j < bodies.length; j++) {
          const dx = bodies[j].x - bodies[i].x;
          const dy = bodies[j].y - bodies[i].y;
          const dist = Math.max(0.001, Math.hypot(dx, dy));
          const minD = (bodies[i].r + bodies[j].r) * 0.96;
          if (dist < minD) {
            const nx = dx / dist;
            const ny = dy / dist;
            const ov = (minD - dist) * 0.5;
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

      for (const f of fish) {
        const fy = height * f.yFrac + Math.sin(time * 1.8 + f.phase) * 10;
        if (Math.hypot(f.x - ptrX, fy - ptrY) < 135) {
          f.dir = f.x >= ptrX ? 1 : -1;
          f.flee = ptrActive ? 190 : 115;
        } else {
          f.flee *= Math.max(0, 1 - 2.6 * dt);
        }
        f.x += f.dir * (f.speed + f.flee) * dt;
        if (f.x > width - 42) { f.x = width - 42; f.dir = -1; }
        else if (f.x < 42) { f.x = 42; f.dir = 1; }
      }

      if (Math.hypot(crab.x - ptrX, height - 18 - ptrY) < 95) {
        crab.dir = crab.x >= ptrX ? 1 : -1;
        crab.scurry = 95;
      } else {
        crab.scurry *= Math.max(0, 1 - 2.4 * dt);
      }
      crab.phase += dt * (7 + crab.scurry * 0.12);
      crab.x += crab.dir * (crab.speed + crab.scurry) * dt;
      if (crab.x > width - 36) { crab.x = width - 36; crab.dir = -1; }
      else if (crab.x < 36) { crab.x = 36; crab.dir = 1; }

      for (const b of bubbles) {
        b.y -= b.vy * dt;
        b.wobble += dt * 3;
        b.x += Math.sin(b.wobble) * 14 * dt;
        if (b.y < waterAtX(b.x) + 6) {
          b.y = height - (16 + Math.random() * 24);
          b.x = 24 + Math.random() * Math.max(48, width - 48);
        }
      }

      for (let i = droplets.length - 1; i >= 0; i--) {
        const d = droplets[i];
        d.vy += gravity * dt;
        d.x += d.vx * dt;
        d.y += d.vy * dt;
        d.life -= dt;
        if (d.life <= 0 || d.y >= height + 20) droplets.splice(i, 1);
      }

      if (winter) {
        for (const s of snow) {
          s.y += s.vy * dt;
          s.x += (s.vx + Math.sin(time * 1.4 + s.y * 0.02) * 16) * dt;
          if (s.y > height * 0.42) { s.y = -8; s.x = Math.random() * width; }
        }
      }

      for (let i = shards.length - 1; i >= 0; i--) {
        const s = shards[i];
        const wy = waterAtX(s.x);
        const sl = slopeAtX(s.x);
        const dep = Math.max(0, Math.min(1, (s.y + 8 - wy) / 22));
        s.vy += (gravity - (dep / s.density) * gravity) * dt;
        const ld = dep > 0 ? 3.1 : 0.25;
        s.vx *= Math.max(0, 1 - ld * dt);
        s.vy *= Math.max(0, 1 - ld * dt);
        s.x += s.vx * dt;
        s.y += s.vy * dt;
        s.omega = (s.omega + (sl * 0.7 - s.angle) * 4 * dt) * Math.max(0, 1 - 3.5 * dt);
        s.angle += s.omega * dt;
        s.melt -= dt * 0.095;
        if (s.melt <= 0.02) shards.splice(i, 1);
      }

      if (buoyEl) {
        const wy = waterAtX(width * 0.5);
        const sl = slopeAtX(width * 0.5);
        const deg = Math.max(-9, Math.min(9, sl * 18));
        const top = Math.max(92, Math.min(height - 96, wy - 34));
        buoyEl.style.transform = `translate(-50%, ${top.toFixed(1)}px) rotate(${deg.toFixed(2)}deg)`;
      }
      if (frostEl) frostEl.style.opacity = freezeAlpha.toFixed(3);
      if (statusEl) {
        const nextText = !winter ? '' : shattered ? 'Ice shattered · waves unlocked' : iceStress > 0.01 ? `Cracking ice ${Math.min(99, Math.round(iceStress * 100))}%` : 'Frozen surface · tap or shake to shatter';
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
      sky.addColorStop(0, winter ? '#05101e' : '#040b18');
      sky.addColorStop(0.65, winter ? '#0e2948' : '#0a1c36');
      sky.addColorStop(1, winter ? '#19436b' : '#102e54');
      ctx.fillStyle = sky;
      ctx.fillRect(0, 0, width, height);

      ctx.save();
      ctx.globalAlpha = winter ? 0.24 : 0.16;
      ctx.fillStyle = winter ? '#bae6fd' : '#7dd3fc';
      ctx.beginPath();
      ctx.arc(width * 0.72, height * 0.16, 64, 0, Math.PI * 2);
      ctx.fill();
      ctx.globalAlpha = 0.55;
      ctx.fillStyle = '#e0f2fe';
      ctx.beginPath();
      ctx.arc(width * 0.72, height * 0.16, 20, 0, Math.PI * 2);
      ctx.fill();
      ctx.restore();

      // Back wave
      ctx.save();
      ctx.beginPath();
      ctx.moveTo(0, height);
      const stepX = width / (SPRING_COLS - 1);
      for (let i = 0; i < SPRING_COLS; i++) {
        const x = i * stepX;
        ctx.lineTo(x, waterY[i] - 9 + Math.sin(x * 0.015 - time * 1.9) * 5);
      }
      ctx.lineTo(width, height);
      ctx.closePath();
      const bg = ctx.createLinearGradient(0, height * 0.28, 0, height);
      bg.addColorStop(0, winter ? 'rgba(30,88,138,0.52)' : 'rgba(14,94,152,0.48)');
      bg.addColorStop(1, winter ? 'rgba(7,25,50,0.94)' : 'rgba(4,21,44,0.94)');
      ctx.fillStyle = bg;
      ctx.fill();
      ctx.restore();

      // God rays
      ctx.save();
      for (let i = 0; i < 5; i++) {
        const tx = width * (0.14 + i * 0.18) + Math.sin(time * 0.45 + i) * 24;
        const ty = waterAtX(tx);
        const bx = tx + 75 + Math.cos(time * 0.35 + i * 0.7) * 28;
        const ray = ctx.createLinearGradient(tx, ty, bx, height * 0.95);
        ray.addColorStop(0, winter ? 'rgba(186,230,253,0.14)' : 'rgba(125,211,252,0.18)');
        ray.addColorStop(0.75, 'rgba(56,189,248,0.05)');
        ray.addColorStop(1, 'rgba(14,165,233,0)');
        ctx.fillStyle = ray;
        ctx.beginPath();
        ctx.moveTo(tx - (18 + i * 4), ty);
        ctx.lineTo(tx + (18 + i * 4), ty);
        ctx.lineTo(bx + (68 + i * 11), height * 0.96);
        ctx.lineTo(bx - (68 + i * 11), height * 0.96);
        ctx.closePath();
        ctx.fill();
      }
      ctx.restore();

      // Kelp
      ctx.save();
      ctx.lineCap = 'round';
      ctx.lineWidth = 7;
      ctx.strokeStyle = winter ? 'rgba(45,212,191,0.34)' : 'rgba(20,184,166,0.44)';
      [0.09, 0.17, 0.81, 0.88, 0.94].forEach((f, idx) => {
        const x0 = width * f;
        const sw = Math.sin(time * 1.45 + idx * 1.3) * 16;
        const kh = 84 + (idx % 3) * 28;
        ctx.beginPath();
        ctx.moveTo(x0, height - 14);
        ctx.quadraticCurveTo(x0 + sw * 0.55, height - 14 - kh * 0.55, x0 + sw, height - 14 - kh);
        ctx.stroke();
      });
      ctx.restore();

      // Fish
      for (const f of fish) {
        const y = height * f.yFrac + Math.sin(time * 1.8 + f.phase) * 10;
        const wag = Math.sin(time * (7.5 + f.flee * 0.08) + f.phase) * 0.32;
        ctx.save();
        ctx.translate(f.x, y);
        ctx.scale(f.dir * f.scale, f.scale);
        ctx.save();
        ctx.translate(-15, 0);
        ctx.rotate(wag);
        ctx.fillStyle = f.fin;
        ctx.beginPath();
        ctx.moveTo(0, 0); ctx.lineTo(-12, -8.5); ctx.lineTo(-12, 8.5); ctx.closePath(); ctx.fill();
        ctx.restore();
        ctx.fillStyle = f.fin;
        ctx.beginPath();
        ctx.moveTo(-4, -7); ctx.lineTo(3, -14); ctx.lineTo(7, -6.5); ctx.closePath(); ctx.fill();
        ctx.fillStyle = f.body;
        ctx.beginPath(); ctx.ellipse(0, 0, 17, 9.5, 0, 0, Math.PI * 2); ctx.fill();
        ctx.fillStyle = '#fff';
        ctx.beginPath(); ctx.arc(9.5, -2, 2.7, 0, Math.PI * 2); ctx.fill();
        ctx.fillStyle = '#0f172a';
        ctx.beginPath(); ctx.arc(10.3, -2, 1.3, 0, Math.PI * 2); ctx.fill();
        ctx.restore();
      }

      // Crab
      ctx.save();
      ctx.translate(crab.x, height - 19);
      const legS = Math.sin(crab.phase) * 3.5;
      ctx.strokeStyle = '#dc2626'; ctx.lineWidth = 2.4; ctx.lineCap = 'round';
      for (const s of [-1, 1]) {
        for (let l = 0; l < 3; l++) {
          const sx = s * (7 + l * 4.2);
          const st = l % 2 === 0 ? legS : -legS;
          ctx.beginPath(); ctx.moveTo(sx, 2); ctx.lineTo(sx + s * 6, 7 + st * 0.4); ctx.lineTo(sx + s * 9, 11 + st * 0.7); ctx.stroke();
        }
      }
      const pinch = Math.abs(Math.sin(time * 4)) * 3;
      for (const s of [-1, 1]) {
        ctx.strokeStyle = '#ef4444'; ctx.lineWidth = 2.8;
        ctx.beginPath(); ctx.moveTo(s * 10, -3); ctx.lineTo(s * 17, -10 - pinch * 0.4); ctx.stroke();
        ctx.fillStyle = '#f87171';
        ctx.beginPath(); ctx.arc(s * 18, -11.5 - pinch * 0.4, 4.2, 0, Math.PI * 2); ctx.fill();
      }
      ctx.fillStyle = '#ef4444';
      ctx.beginPath(); ctx.ellipse(0, 0, 13.5, 8.2, 0, 0, Math.PI * 2); ctx.fill();
      for (const s of [-1, 1]) {
        ctx.fillStyle = '#fff'; ctx.beginPath(); ctx.arc(s * 4.6, -8.5, 2.4, 0, Math.PI * 2); ctx.fill();
        ctx.fillStyle = '#0f172a'; ctx.beginPath(); ctx.arc(s * 4.6, -8.5, 1.1, 0, Math.PI * 2); ctx.fill();
      }
      ctx.restore();

      // 2.5D Digits
      for (const b of bodies) {
        const px = Math.round(b.r * 2.25);
        ctx.save();
        ctx.translate(b.x, b.y);
        ctx.rotate(b.angle);
        ctx.font = `800 ${px}px 'Inter', system-ui, sans-serif`;
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillStyle = 'rgba(12,74,110,0.85)';
        ctx.fillText(b.label, 5, 7);
        const g = ctx.createLinearGradient(0, -b.r, 0, b.r);
        g.addColorStop(0, '#ffffff'); g.addColorStop(0.45, '#bae6fd'); g.addColorStop(1, '#38bdf8');
        ctx.shadowColor = 'rgba(56,189,248,0.42)'; ctx.shadowBlur = 18;
        ctx.fillStyle = g; ctx.fillText(b.label, 0, 0);
        ctx.shadowBlur = 0; ctx.lineWidth = 2; ctx.strokeStyle = 'rgba(255,255,255,0.72)';
        ctx.strokeText(b.label, 0, 0);
        ctx.restore();
      }

      // Front Wave
      ctx.save();
      ctx.beginPath();
      ctx.moveTo(0, height);
      traceWave(0);
      ctx.lineTo(width, height);
      ctx.closePath();
      const fg = ctx.createLinearGradient(0, height * WATER_RATIO - 10, 0, height);
      fg.addColorStop(0, winter ? 'rgba(125,211,252,0.34)' : 'rgba(56,189,248,0.32)');
      fg.addColorStop(0.36, winter ? 'rgba(14,116,144,0.46)' : 'rgba(2,132,199,0.44)');
      fg.addColorStop(1, 'rgba(5,28,60,0.78)');
      ctx.fillStyle = fg;
      ctx.fill();
      ctx.beginPath();
      traceWave(0);
      ctx.lineWidth = 2.6;
      ctx.strokeStyle = winter ? 'rgba(224,242,254,0.85)' : 'rgba(186,230,253,0.78)';
      ctx.stroke();
      ctx.restore();

      // Seabed & bubbles
      ctx.save();
      ctx.beginPath(); ctx.moveTo(0, height); ctx.lineTo(0, height - 16);
      ctx.quadraticCurveTo(width * 0.28, height - 28, width * 0.56, height - 16);
      ctx.quadraticCurveTo(width * 0.8, height - 7, width, height - 20);
      ctx.lineTo(width, height); ctx.closePath();
      const fl = ctx.createLinearGradient(0, height - 28, 0, height);
      fl.addColorStop(0, '#102a45'); fl.addColorStop(1, '#061120');
      ctx.fillStyle = fl; ctx.fill();
      for (const b of bubbles) {
        ctx.strokeStyle = 'rgba(186,230,253,0.48)'; ctx.lineWidth = 1.2;
        ctx.beginPath(); ctx.arc(b.x, b.y, b.r, 0, Math.PI * 2); ctx.stroke();
        ctx.fillStyle = 'rgba(255,255,255,0.35)';
        ctx.beginPath(); ctx.arc(b.x - b.r * 0.3, b.y - b.r * 0.3, b.r * 0.28, 0, Math.PI * 2); ctx.fill();
      }
      ctx.restore();

      // Ice crust & cracks
      if (winter && !shattered && freezeAlpha > 0.03) {
        ctx.save();
        ctx.globalAlpha = freezeAlpha;
        ctx.beginPath();
        traceWave(-7);
        for (let i = SPRING_COLS - 1; i >= 0; i--) ctx.lineTo(i * stepX, waterY[i] + 14);
        ctx.closePath();
        const ig = ctx.createLinearGradient(0, height * WATER_RATIO - 10, 0, height * WATER_RATIO + 22);
        ig.addColorStop(0, 'rgba(240,249,255,0.86)');
        ig.addColorStop(0.48, 'rgba(186,230,253,0.72)');
        ig.addColorStop(1, 'rgba(125,211,252,0.56)');
        ctx.fillStyle = ig; ctx.fill();
        ctx.lineWidth = 2; ctx.strokeStyle = 'rgba(255,255,255,0.85)'; ctx.stroke();
        if (cracks.length) {
          ctx.strokeStyle = 'rgba(255,255,255,0.94)'; ctx.lineWidth = 1.65; ctx.lineCap = 'round';
          for (const c of cracks) {
            if (iceStress >= c.t) {
              ctx.beginPath(); ctx.moveTo(c.x1, c.y1); ctx.lineTo(c.x2, c.y2); ctx.stroke();
            }
          }
        }
        ctx.restore();
      }

      // Shards & droplets & snow
      for (const s of shards) {
        ctx.save();
        ctx.translate(s.x, s.y);
        ctx.rotate(s.angle);
        ctx.globalAlpha = Math.max(0, Math.min(0.9, s.melt));
        ctx.beginPath();
        s.pts.forEach((p, idx) => (idx === 0 ? ctx.moveTo(p[0], p[1]) : ctx.lineTo(p[0], p[1])));
        ctx.closePath();
        ctx.fillStyle = 'rgba(224,242,254,0.82)'; ctx.fill();
        ctx.lineWidth = 1.4; ctx.strokeStyle = 'rgba(255,255,255,0.92)'; ctx.stroke();
        ctx.restore();
      }
      ctx.save();
      for (const d of droplets) {
        ctx.globalAlpha = Math.max(0, Math.min(0.9, d.life * 1.1));
        ctx.fillStyle = d.icy ? '#e0f2fe' : '#bae6fd';
        ctx.beginPath(); ctx.arc(d.x, d.y, d.r, 0, Math.PI * 2); ctx.fill();
      }
      if (winter) {
        ctx.fillStyle = '#f0f9ff';
        for (const s of snow) {
          ctx.globalAlpha = s.alpha;
          ctx.beginPath(); ctx.arc(s.x, s.y, s.r, 0, Math.PI * 2); ctx.fill();
        }
      }
      ctx.restore();
    }

    canvas.addEventListener('pointerdown', (e) => {
      const rect = canvas.getBoundingClientRect();
      const x = e.clientX - rect.left;
      const y = e.clientY - rect.top;
      ptrX = x; ptrY = y; ptrActive = true; ptrDown = true; dragVx = 0; dragVy = 0;
      let hit = -1, bestD = Infinity;
      bodies.forEach((b, i) => {
        const d = Math.hypot(b.x - x, b.y - y);
        if (d <= b.r * 1.18 && d < bestD) { bestD = d; hit = i; }
      });
      if (hit >= 0) { dragIdx = hit; return; }
      const wy = waterAtX(x);
      if (winter && !shattered && y >= wy - 36) applyIceStress(x, 0.34);
      else splash(x, 340, 10);
    });

    canvas.addEventListener('pointermove', (e) => {
      const rect = canvas.getBoundingClientRect();
      const x = e.clientX - rect.left;
      const y = e.clientY - rect.top;
      const dx = x - ptrX, dy = y - ptrY;
      ptrX = x; ptrY = y;
      if (ptrDown || (e.buttons || 0) > 0) {
        ptrActive = true;
        dragVx = Math.max(-760, Math.min(760, dx * 42));
        dragVy = Math.max(-760, Math.min(760, dy * 42));
        if (dragIdx >= 0) {
          const b = bodies[dragIdx];
          b.x = Math.max(b.r + 10, Math.min(width - b.r - 10, x));
          b.y = Math.max(b.r + 10, Math.min(height - b.r - 26, y));
          b.vx = dragVx; b.vy = dragVy;
          return;
        }
        if (Math.abs(y - waterAtX(x)) < 68 && Math.abs(dx) + Math.abs(dy) > 3) {
          if (winter && !shattered) {
            if (Math.abs(dx) + Math.abs(dy) > 16) applyIceStress(x, 0.08);
          } else {
            splash(x, Math.max(-220, Math.min(240, dy * 12 + Math.abs(dx) * 5)), 2);
          }
        }
      }
    });

    const releasePointer = () => {
      if (dragIdx >= 0) {
        const b = bodies[dragIdx];
        b.vx = dragVx; b.vy = dragVy;
        b.omega = Math.max(-3, Math.min(3, dragVx * 0.008));
        dragIdx = -1;
        playSplash(0.8);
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
      if (Math.hypot(jx, jy) > 6.5) {
        triggerShake(Math.max(-360, Math.min(360, jx * 28)), Math.max(-260, Math.min(260, jy * 24)));
      }
    });
    window.addEventListener('deviceorientation', (e) => {
      if (typeof e.gamma === 'number') targetTiltX = Math.max(-0.55, Math.min(0.55, e.gamma / 42));
    });

    resize();
    spawnBodies();
    requestAnimationFrame(step);

    return {
      setWinter(on) {
        winter = !!on;
        if (winter) this.resetIce();
        else { iceStress = 0; shattered = false; cracks.length = 0; }
      },
      resetIce() {
        iceStress = 0; shattered = false; cracks.length = 0; shards = [];
        for (let i = 0; i < SPRING_COLS; i++) waterVy[i] *= 0.15;
        playCrack(false);
      },
      shake() {
        triggerShake(Math.sin(time) >= 0 ? 260 : -260, 220);
      },
      setSound(on) {
        soundEnabled = !!on;
        if (soundEnabled) { ensureAudio(); playSplash(0.65); }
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
