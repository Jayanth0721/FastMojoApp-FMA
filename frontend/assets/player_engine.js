// FastMojoApp Web Audio, gesture, and fullscreen engine (moved out of media_player.rs)
// Checked in CI with: node --check frontend/assets/player_engine.js

                window.__fastmojo_player = window.__fastmojo_player || {
                    audioCtx: null,
                    sourceNode: null,
                    gainNode: null,
                    delayNode: null,
                    filters: [],
                    init: function() {
                        let v = document.querySelector('.player-video');
                        if (!v) return;
                        try {
                            if (!this.audioCtx) {
                                let AudioCtx = window.AudioContext || window.webkitAudioContext;
                                if (AudioCtx) this.audioCtx = new AudioCtx();
                            }
                            if (this.audioCtx && !this.sourceNode) {
                                this.sourceNode = this.audioCtx.createMediaElementSource(v);
                                this.gainNode = this.audioCtx.createGain();
                                this.delayNode = this.audioCtx.createDelay(5.0);
                                let freqs = [60, 250, 1000, 4000, 12000];
                                let types = ['lowshelf', 'peaking', 'peaking', 'peaking', 'highshelf'];
                                this.filters = freqs.map((freq, i) => {
                                    let f = this.audioCtx.createBiquadFilter();
                                    f.type = types[i];
                                    f.frequency.value = freq;
                                    f.gain.value = 0;
                                    return f;
                                });
                                let last = this.sourceNode.connect(this.delayNode);
                                for (let f of this.filters) { last = last.connect(f); }
                                last.connect(this.gainNode).connect(this.audioCtx.destination);
                            }
                            if (this.audioCtx && this.audioCtx.state === 'suspended') {
                                this.audioCtx.resume();
                            }
                        } catch(e) {
                            console.warn("FastMojo Web Audio init:", e);
                        }
                    },
                    setVolume: function(percent) {
                        let clamped = Math.max(0, Math.min(200, Math.round(percent)));
                        window.__fma_volume = clamped;
                        let gainVal = clamped / 100.0;
                        let alt = document.getElementById('theatre-alt-audio');
                        if (window.__fma_has_alt && alt && alt.getAttribute('src')) {
                            alt.volume = Math.min(1.0, gainVal);
                            if (this.gainNode) this.gainNode.gain.value = 0;
                        } else if (this.gainNode) {
                            this.gainNode.gain.value = gainVal;
                        } else {
                            let v = document.querySelector('.player-video');
                            if (v) v.volume = Math.min(1.0, gainVal);
                        }
                    },
                    syncAltAudio: function(hasAlt, uiMuted, volPct, startSec) {
                        let v = document.querySelector('.player-video');
                        let alt = document.getElementById('theatre-alt-audio');
                        window.__fma_has_alt = !!hasAlt;
                        if (typeof startSec === 'number' && isFinite(startSec)) {
                            window.__fma_alt_start_sec = Math.max(0, startSec);
                        }
                        if (!v) return;
                        this.init();
                        if (this.audioCtx && this.audioCtx.state === 'suspended') {
                            this.audioCtx.resume().catch(function(){});
                        }
                        if (hasAlt && alt && alt.getAttribute('src')) {
                            v.muted = true;
                            if (this.gainNode) this.gainNode.gain.value = 0;
                            alt.muted = !!uiMuted;
                            alt.playbackRate = v.playbackRate || 1.0;
                            alt.volume = Math.min(1.0, Math.max(0, Math.min(200, volPct || 100)) / 100.0);
                            let base = window.__fma_alt_start_sec || 0;
                            let relTarget = Math.max(0, (v.currentTime || 0) - base);
                            if (alt.readyState >= 1 && isFinite(relTarget) && Math.abs((alt.currentTime || 0) - relTarget) > 0.45) {
                                try {
                                    if (alt.seekable && alt.seekable.length > 0 && relTarget <= alt.seekable.end(alt.seekable.length - 1)) {
                                        alt.currentTime = relTarget;
                                    }
                                } catch (_) {}
                            }
                            if (!v.paused) alt.play().catch(function(){});
                            else alt.pause();
                        } else {
                            if (alt) {
                                try { alt.pause(); alt.removeAttribute('src'); } catch (_) {}
                            }
                            v.muted = !!uiMuted;
                            this.setVolume(volPct || 100);
                        }
                    },
                    gestureHudTimer: null,
                    showGestureHud: function(label) {
                        let el = document.getElementById('theatre-gesture-hud');
                        if (!el) return;
                        el.textContent = label;
                        el.classList.add('is-visible');
                        clearTimeout(this.gestureHudTimer);
                        this.gestureHudTimer = setTimeout(function() {
                            el.classList.remove('is-visible');
                        }, 750);
                    },
                    setBrightness: function(norm) {
                        let b = Math.max(0.05, Math.min(1.0, norm));
                        window.__fma_brightness = b;
                        if (window.FastMojoNative) {
                            try {
                                window.FastMojoNative.postMessage(JSON.stringify({ type: 'set_brightness', value: b }));
                            } catch (_) {}
                        } else {
                            let r = document.getElementById('fastmojo-theatre-root');
                            if (r) r.style.setProperty('--fma-brightness', String((0.35 + b * 0.95).toFixed(3)));
                        }
                    },
                    resetBrightness: function() {
                        window.__fma_brightness = 0.75;
                        let r = document.getElementById('fastmojo-theatre-root');
                        if (r) r.style.removeProperty('--fma-brightness');
                        if (window.FastMojoNative) {
                            try {
                                window.FastMojoNative.postMessage(JSON.stringify({ type: 'set_brightness', value: -1 }));
                            } catch (_) {}
                        }
                    },
                    bindGestures: function() {
                        let self = this;
                        let stage = document.querySelector('.theatre-video-stage');
                        if (!stage || stage.dataset.gesturesBound === '1') return;
                        stage.dataset.gesturesBound = '1';
                        stage.style.touchAction = 'none';
                        let vInit = document.querySelector('.player-video');
                        if (vInit) vInit.style.touchAction = 'none';
                        if (typeof window.__fma_volume !== 'number') window.__fma_volume = 100;
                        if (typeof window.__fma_brightness !== 'number') window.__fma_brightness = 0.75;
                        let activeId = null;
                        let startX = 0, startY = 0, startVol = 100, startBright = 0.75, startTime = 0, startDur = 0;
                        let lastX = 0, lastY = 0;
                        let pendingSeekTime = null;
                        let stageRect = null;
                        let dragMode = null;
                        let fmtSeek = function(sec) {
                            sec = Math.max(0, Math.floor(sec || 0));
                            let m = Math.floor(sec / 60), s = sec % 60;
                            return m + ':' + (s < 10 ? '0' : '') + s;
                        };
                        let readGesturePrefs = function() {
                            let defaults = {
                                gallery_swipe: 'next_prev',
                                gallery_double_tap: 'favorite',
                                video_swipe_h: 'next_prev',
                                video_swipe_v: 'volume_brightness',
                                video_double_tap: 'fullscreen'
                            };
                            let pick = function(v, allowed, fb) {
                                return allowed.indexOf(v) >= 0 ? v : fb;
                            };
                            try {
                                let raw = localStorage.getItem('fma_gesture_prefs');
                                if (!raw) return defaults;
                                let p = JSON.parse(raw) || {};
                                return {
                                    gallery_swipe: pick(p.gallery_swipe, ['next_prev', 'off'], defaults.gallery_swipe),
                                    gallery_double_tap: pick(p.gallery_double_tap, ['favorite', 'controls', 'off'], defaults.gallery_double_tap),
                                    video_swipe_h: pick(p.video_swipe_h, ['next_prev', 'seek', 'off'], defaults.video_swipe_h),
                                    video_swipe_v: pick(p.video_swipe_v, ['volume_brightness', 'volume', 'brightness', 'off'], defaults.video_swipe_v),
                                    video_double_tap: pick(p.video_double_tap, ['fullscreen', 'play_pause', 'seek', 'off'], defaults.video_double_tap)
                                };
                            } catch (_) {
                                return defaults;
                            }
                        };
                        let shouldIgnore = function(target) {
                            if (!target || !target.closest) return false;
                            return !!target.closest('button, input, a, select, label, .mx-top-bar, .mx-quick-strip, .mx-bottom-bar, .player-drawer-backdrop, .projector-silent-overlay, .theatre-scrubber-bar');
                        };
                        let beginGesture = function(id, x, y, target) {
                            let root = document.getElementById('fastmojo-theatre-root');
                            if (root && root.classList.contains('is-locked')) return false;
                            if (shouldIgnore(target)) return false;
                            let v = document.querySelector('.player-video');
                            activeId = id;
                            startX = x;
                            startY = y;
                            lastX = x;
                            lastY = y;
                            stageRect = stage.getBoundingClientRect();
                            startVol = typeof window.__fma_volume === 'number' ? window.__fma_volume : 100;
                            startBright = typeof window.__fma_brightness === 'number' ? window.__fma_brightness : 0.75;
                            startTime = v ? (v.currentTime || 0) : 0;
                            startDur = v && isFinite(v.duration) && v.duration > 0 ? v.duration : 0;
                            pendingSeekTime = null;
                            dragMode = null;
                            return true;
                        };
                        let moveGesture = function(id, x, y, ev) {
                            if (activeId === null || id !== activeId || !stageRect) return;
                            lastX = x;
                            lastY = y;
                            let dx = x - startX;
                            let dy = y - startY;
                            let prefs = readGesturePrefs();
                            if (!dragMode) {
                                if (Math.abs(dx) > 10 && Math.abs(dx) >= Math.abs(dy)) {
                                    if (prefs.video_swipe_h === 'off') return;
                                    dragMode = 'seek';
                                } else if (Math.abs(dy) > 10 && Math.abs(dy) > Math.abs(dx)) {
                                    if (prefs.video_swipe_v === 'off') return;
                                    let relX = (startX - stageRect.left) / Math.max(1, stageRect.width);
                                    if (prefs.video_swipe_v === 'volume') {
                                        dragMode = 'volume';
                                    } else if (prefs.video_swipe_v === 'brightness') {
                                        dragMode = 'brightness';
                                    } else {
                                        dragMode = relX >= 0.5 ? 'volume' : 'brightness';
                                    }
                                }
                            }
                            if (!dragMode) return;
                            if (ev && ev.cancelable) ev.preventDefault();
                            if (dragMode === 'seek') {
                                if (prefs.video_swipe_h === 'seek') {
                                    let span = Math.min(120, Math.max(30, startDur || 120));
                                    let delta = Math.round((dx / Math.max(1, stageRect.width)) * span);
                                    let target = Math.max(0, startTime + delta);
                                    if (startDur > 0) target = Math.min(startDur, target);
                                    self.showGestureHud((delta >= 0 ? '+' : '') + delta + 's (' + fmtSeek(target) + ')');
                                } else if (dx < -45) {
                                    let nxt = document.getElementById('theatre-next-btn');
                                    self.showGestureHud(nxt ? 'Next video »' : 'Last video');
                                } else if (dx > 45) {
                                    let prv = document.getElementById('theatre-prev-btn');
                                    self.showGestureHud(prv ? '« Previous video' : 'First video');
                                }
                            } else if (dragMode === 'volume') {
                                let deltaRatio = -dy / Math.max(120, stageRect.height);
                                let nextVol = Math.max(0, Math.min(200, Math.round(startVol + deltaRatio * 200)));
                                self.setVolume(nextVol);
                                self.showGestureHud('Volume ' + nextVol + '%');
                            } else {
                                let deltaRatio = -dy / Math.max(120, stageRect.height);
                                let nextBright = Math.max(0.05, Math.min(1.0, startBright + deltaRatio));
                                self.setBrightness(nextBright);
                                self.showGestureHud('Brightness ' + Math.round(nextBright * 100) + '%');
                            }
                        };
                        let finishGesture = function(id, tapX) {
                            if (activeId === null || id !== activeId) return;
                            let wasDrag = dragMode !== null;
                            let wasMode = dragMode;
                            let seekCommit = pendingSeekTime;
                            let rect = stageRect;
                            let x = typeof tapX === 'number' ? tapX : lastX;
                            activeId = null;
                            dragMode = null;
                            pendingSeekTime = null;
                            stageRect = null;
                            if (wasDrag) {
                                if (wasMode === 'seek') {
                                    let dxFinal = x - startX;
                                    let prefs = readGesturePrefs();
                                    if (prefs.video_swipe_h === 'seek') {
                                        let v = document.querySelector('.player-video');
                                        if (v) {
                                            let baseDur = startDur || (isFinite(v.duration) && v.duration > 0 ? v.duration : 0);
                                            let span = Math.min(120, Math.max(30, baseDur || 120));
                                            let delta = Math.round((dxFinal / Math.max(1, rect ? rect.width : 300)) * span);
                                            let target = Math.max(0, startTime + delta);
                                            if (baseDur > 0) target = Math.min(baseDur, target);
                                            v.currentTime = target;
                                            self.syncScrubberUi(target, v.duration || 0);
                                            self.showGestureHud((delta >= 0 ? '+' : '') + delta + 's');
                                        }
                                    } else if (prefs.video_swipe_h === 'next_prev') {
                                        if (dxFinal < -45) {
                                            let nxt = document.getElementById('theatre-next-btn');
                                            if (nxt) nxt.click();
                                        } else if (dxFinal > 45) {
                                            let prv = document.getElementById('theatre-prev-btn');
                                            if (prv) prv.click();
                                        }
                                    }
                                }
                                return;
                            }
                            if (!rect) return;
                            let root = document.getElementById('fastmojo-theatre-root');
                            if (root && root.classList.contains('is-locked')) return;
                            let v = document.querySelector('.player-video');
                            if (!v) return;
                            let relX = (x - rect.left) / Math.max(1, rect.width);
                            if (relX < 0.33) {
                                let t = Math.max(0, (v.currentTime || 0) - 10);
                                v.currentTime = t;
                                self.syncScrubberUi(t, v.duration || 0);
                                self.showGestureHud('« 10s');
                            } else if (relX > 0.67) {
                                let dur = isFinite(v.duration) && v.duration > 0 ? v.duration : (v.currentTime || 0) + 10;
                                let t = Math.min(dur, (v.currentTime || 0) + 10);
                                v.currentTime = t;
                                self.syncScrubberUi(t, v.duration || 0);
                                self.showGestureHud('10s »');
                            } else {
                                if (v.paused) {
                                    v.play().catch(function(){});
                                    self.showGestureHud('Playing');
                                } else {
                                    v.pause();
                                    self.showGestureHud('Paused');
                                }
                            }
                        };
                        let cancelGesture = function(id) {
                            if (activeId !== null && id === activeId) {
                                activeId = null;
                                dragMode = null;
                                pendingSeekTime = null;
                                stageRect = null;
                            }
                        };
                        // Dedicated touch events (passive: false) prevent Android WebView from hijacking horizontal swipe.
                        stage.addEventListener('touchstart', function(ev) {
                            if (!ev.touches || ev.touches.length !== 1) return;
                            let t = ev.touches[0];
                            if (beginGesture('t' + t.identifier, t.clientX, t.clientY, ev.target) && ev.cancelable) {
                                ev.preventDefault();
                            }
                        }, { passive: false });
                        stage.addEventListener('touchmove', function(ev) {
                            if (!ev.touches || ev.touches.length !== 1) return;
                            let t = ev.touches[0];
                            moveGesture('t' + t.identifier, t.clientX, t.clientY, ev);
                        }, { passive: false });
                        stage.addEventListener('touchend', function(ev) {
                            let t = ev.changedTouches && ev.changedTouches[0];
                            if (!t) return;
                            if (dragMode !== null && ev.cancelable) ev.preventDefault();
                            finishGesture('t' + t.identifier, t.clientX);
                        }, { passive: false });
                        stage.addEventListener('touchcancel', function(ev) {
                            let t = ev.changedTouches && ev.changedTouches[0];
                            if (t) cancelGesture('t' + t.identifier);
                        }, { passive: true });
                        // Pointer events for mouse / pen (skip touch so Android never double-fires).
                        stage.addEventListener('pointerdown', function(ev) {
                            if (ev.pointerType === 'touch') return;
                            if (ev.button !== 0 && ev.pointerType === 'mouse') return;
                            if (!beginGesture(ev.pointerId, ev.clientX, ev.clientY, ev.target)) return;
                            if (stage.setPointerCapture && ev.pointerId !== undefined) {
                                try { stage.setPointerCapture(ev.pointerId); } catch (_) {}
                            }
                        });
                        stage.addEventListener('pointermove', function(ev) {
                            if (ev.pointerType === 'touch') return;
                            moveGesture(ev.pointerId, ev.clientX, ev.clientY, ev);
                        });
                        stage.addEventListener('pointerup', function(ev) {
                            if (ev.pointerType === 'touch') return;
                            if (stage.releasePointerCapture && ev.pointerId !== undefined) {
                                try { stage.releasePointerCapture(ev.pointerId); } catch (_) {}
                            }
                            finishGesture(ev.pointerId, ev.clientX);
                        });
                        stage.addEventListener('pointercancel', function(ev) {
                            if (ev.pointerType === 'touch') return;
                            cancelGesture(ev.pointerId);
                        });
                    },
                    setAudioDelay: function(sec) {
                        if (this.delayNode) {
                            this.delayNode.delayTime.value = Math.max(0, Math.min(5.0, sec));
                        }
                    },
                    setEqPreset: function(preset) {
                        let presets = {
                            'flat': [0, 0, 0, 0, 0],
                            'bass_boost': [8, 5, 1, 0, 0],
                            'vocal': [-2, 2, 7, 5, 1],
                            'cinema': [6, 3, -1, 4, 6],
                            'rock': [5, 3, -1, 3, 5],
                            'treble_boost': [-1, 0, 2, 6, 8]
                        };
                        let gains = presets[preset] || presets['flat'];
                        if (this.filters) {
                            gains.forEach((g, i) => {
                                if (this.filters[i]) this.filters[i].gain.value = g;
                            });
                        }
                    },
                    setEqBand: function(bandIdx, db) {
                        if (this.filters && this.filters[bandIdx]) {
                            this.filters[bandIdx].gain.value = db;
                        }
                    },
                    takeScreenshot: function(title) {
                        let v = document.querySelector('.player-video');
                        if (!v || !v.videoWidth || !v.videoHeight) return;
                        let canvas = document.createElement('canvas');
                        canvas.width = v.videoWidth;
                        canvas.height = v.videoHeight;
                        let ctx = canvas.getContext('2d', { alpha: false, willReadFrequently: false });
                        if (ctx) {
                            ctx.imageSmoothingEnabled = true;
                            ctx.imageSmoothingQuality = 'high';
                            ctx.drawImage(v, 0, 0, canvas.width, canvas.height);
                            canvas.toBlob(function(blob) {
                                if (!blob) return;
                                let url = URL.createObjectURL(blob);
                                let a = document.createElement('a');
                                let safeTitle = (title || 'movie').replace(/[^a-zA-Z0-9._-]/g, '_');
                                let curTime = Math.floor(v.currentTime);
                                let mins = Math.floor(curTime / 60);
                                let secs = curTime % 60;
                                a.download = safeTitle + '_master_' + canvas.width + 'x' + canvas.height + '_' + mins + 'm' + secs + 's.png';
                                a.href = url;
                                a.click();
                                setTimeout(function() { URL.revokeObjectURL(url); }, 15000);
                            }, 'image/png');
                        }
                    },
                    origCues: null,
                    setSubOffset: function(offsetSec) {
                        let v = document.querySelector('.player-video');
                        if (!v || !v.textTracks || !v.textTracks[0]) return;
                        let track = v.textTracks[0];
                        if (!track.cues) return;
                        if (!this.origCues || this.origCues.length !== track.cues.length) {
                            this.origCues = [];
                            for (let i = 0; i < track.cues.length; i++) {
                                this.origCues.push({ start: track.cues[i].startTime, end: track.cues[i].endTime });
                            }
                        }
                        for (let i = 0; i < track.cues.length; i++) {
                            if (this.origCues[i]) {
                                track.cues[i].startTime = Math.max(0, this.origCues[i].start + offsetSec);
                                track.cues[i].endTime = Math.max(0, this.origCues[i].end + offsetSec);
                            }
                        }
                    },
                    updateSubStyle: function(size, color, bgOpacity, outline, weight) {
                        let style = document.getElementById('sub-custom-style') || document.createElement('style');
                        style.id = 'sub-custom-style';
                        let alpha = (bgOpacity / 100.0).toFixed(2);
                        let shadowCss = 'none';
                        if (outline === 'shadow') {
                            shadowCss = '0 2px 4px rgba(0,0,0,0.9), 0 0 2px rgba(0,0,0,0.9)';
                        } else if (outline === 'outline') {
                            shadowCss = '-1.5px -1.5px 0 #000, 1.5px -1.5px 0 #000, -1.5px 1.5px 0 #000, 1.5px 1.5px 0 #000, 0 2px 4px rgba(0,0,0,0.8)';
                        } else if (outline === 'glow') {
                            shadowCss = '0 0 8px rgba(0,0,0,0.95), 0 0 12px rgba(0,0,0,0.8)';
                        }
                        let fontWeight = weight === 'bold' ? '700' : '500';
                        style.innerHTML = 'video::cue { font-size: ' + size + 'px !important; color: ' + color + ' !important; background-color: rgba(0, 0, 0, ' + alpha + ') !important; text-shadow: ' + shadowCss + ' !important; font-weight: ' + fontWeight + ' !important; font-family: "Roboto Medium", Roboto, "Segoe UI", sans-serif !important; line-height: 1.35 !important; } video.player-video::-webkit-media-text-track-container { transform: translateY(-56px) !important; transition: transform 200ms ease !important; } .player-theatre-root:not(.hud-hidden) video.player-video::-webkit-media-text-track-container { transform: translateY(-96px) !important; }';
                        if (!document.getElementById('sub-custom-style')) {
                            document.head.appendChild(style);
                        }
                    },
                    updateMetaBadge: function() {
                        let v = document.querySelector('.player-video');
                        let b = document.getElementById('theatre-live-meta');
                        if (v && b && v.videoWidth && v.videoHeight) {
                            let w = v.videoWidth;
                            let h = v.videoHeight;
                            let q = h >= 2160 ? '4K UHD' : (h >= 1440 ? '2K QHD' : (h >= 1080 ? '1080p FHD' : (h >= 720 ? '720p HD' : h + 'p')));
                            let dur = Math.floor(v.duration || 0);
                            let hours = Math.floor(dur / 3600);
                            let mins = Math.floor((dur % 3600) / 60);
                            let secs = dur % 60;
                            let durStr = (hours > 0 ? hours + 'h ' : '') + mins + 'm ' + secs + 's';
                            b.innerText = q + ' (' + w + '×' + h + ') • ' + durStr;
                            b.style.display = 'inline-flex';
                        }
                    },
                    fmtTime: function(sec) {
                        sec = Math.max(0, Math.floor(sec || 0));
                        let h = Math.floor(sec / 3600);
                        let m = Math.floor((sec % 3600) / 60);
                        let s = sec % 60;
                        let p = function(n) { return (n < 10 ? '0' : '') + n; };
                        return h > 0 ? (h + ':' + p(m) + ':' + p(s)) : (p(m) + ':' + p(s));
                    },
                    syncScrubberUi: function(cur, dur) {
                        let fill = document.getElementById('theatre-progress-fill');
                        let thumb = document.getElementById('theatre-scrubber-thumb');
                        let curTxt = document.getElementById('theatre-cur-time');
                        let remTxt = document.getElementById('theatre-rem-time');
                        let validDur = (isFinite(dur) && dur > 0) ? dur : 0;
                        let pct = validDur > 0 ? Math.max(0, Math.min(100, (cur / validDur) * 100)) : 0;
                        if (fill) fill.style.width = pct + '%';
                        if (thumb) thumb.style.left = pct + '%';
                        if (curTxt) curTxt.innerText = this.fmtTime(cur);
                        if (remTxt) remTxt.innerText = validDur > 0 ? ('-' + this.fmtTime(Math.max(0, validDur - cur))) : '--:--';
                    },
                    previewSeekAtClientX: function(clientX) {
                        let v = document.querySelector('.player-video');
                        let t = document.getElementById('theatre-track-wrapper');
                        if (!v || !t) return null;
                        let rect = t.getBoundingClientRect();
                        if (!rect.width) return null;
                        let pct = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
                        let dur = isFinite(v.duration) && v.duration > 0 ? v.duration : 0;
                        if (dur > 0) {
                            let target = pct * dur;
                            this.syncScrubberUi(target, dur);
                            return target;
                        }
                        return null;
                    },
                    commitSeek: function(target) {
                        let v = document.querySelector('.player-video');
                        if (!v || !isFinite(target)) return;
                        let dur = isFinite(v.duration) && v.duration > 0 ? v.duration : 0;
                        if (dur > 0) target = Math.max(0, Math.min(dur, target));
                        try {
                            if (Math.abs((v.currentTime || 0) - target) > 0.05) {
                                v.currentTime = target;
                            }
                            if (this.audioCtx && this.audioCtx.state === 'suspended') {
                                this.audioCtx.resume().catch(function(){});
                            }
                        } catch (_) {}
                    },
                    seekAtClientX: function(clientX) {
                        let target = this.previewSeekAtClientX(clientX);
                        if (target !== null) this.commitSeek(target);
                    },
                    bindScrubber: function() {
                        let self = this;
                        let t = document.getElementById('theatre-track-wrapper');
                        if (!t || t.dataset.seekBound === '1') return;
                        t.dataset.seekBound = '1';
                        let dragging = false;
                        let pendingTarget = null;
                        let wasPlaying = false;
                        t.addEventListener('pointerdown', function(ev) {
                            if (ev.button !== 0 && ev.pointerType === 'mouse') return;
                            ev.stopPropagation();
                            dragging = true;
                            let v = document.querySelector('.player-video');
                            wasPlaying = !!(v && !v.paused);
                            if (t.setPointerCapture && ev.pointerId !== undefined) {
                                try { t.setPointerCapture(ev.pointerId); } catch (_) {}
                            }
                            // Only preview during drag so we don't spam HTTP 206 seeks & stall WebView decoder.
                            pendingTarget = self.previewSeekAtClientX(ev.clientX);
                        });
                        t.addEventListener('pointermove', function(ev) {
                            if (!dragging) return;
                            ev.stopPropagation();
                            pendingTarget = self.previewSeekAtClientX(ev.clientX);
                        });
                        let endDrag = function(ev) {
                            if (!dragging) return;
                            dragging = false;
                            if (t.releasePointerCapture && ev.pointerId !== undefined) {
                                try { t.releasePointerCapture(ev.pointerId); } catch (_) {}
                            }
                            let target = pendingTarget;
                            pendingTarget = null;
                            if (target !== null) {
                                self.commitSeek(target);
                                let v = document.querySelector('.player-video');
                                if (v && wasPlaying) {
                                    v.addEventListener('seeked', function onResume() {
                                        v.removeEventListener('seeked', onResume);
                                        if (self.audioCtx && self.audioCtx.state === 'suspended') {
                                            self.audioCtx.resume().catch(function(){});
                                        }
                                        if (v.paused) v.play().catch(function(){});
                                    });
                                }
                            }
                        };
                        t.addEventListener('pointerup', endDrag);
                        t.addEventListener('pointercancel', endDrag);
                    },
                    bindVideo: function() {
                        let self = this;
                        let v = document.querySelector('.player-video');
                        if (!v) return;
                        this.init();
                        let updateMeta = function() {
                            if (v.videoWidth && v.videoHeight) {
                                let resBadge = document.getElementById('theatre-live-resolution');
                                if (resBadge) {
                                    resBadge.innerText = v.videoWidth + ' × ' + v.videoHeight;
                                    resBadge.style.display = 'inline-flex';
                                }
                            }
                            self.updateMetaBadge();
                            self.syncScrubberUi(v.currentTime || 0, v.duration || 0);
                        };
                        v.onloadedmetadata = updateMeta;
                        v.ondurationchange = updateMeta;
                        if (v.readyState >= 1) updateMeta();
                        v.ontimeupdate = function() {
                            self.syncScrubberUi(v.currentTime || 0, v.duration || 0);
                            if (v.videoWidth && v.videoHeight) updateMeta();
                            let alt = document.getElementById('theatre-alt-audio');
                            if (window.__fma_has_alt && alt && alt.getAttribute('src') && !alt.paused) {
                                let base = window.__fma_alt_start_sec || 0;
                                let relTarget = Math.max(0, (v.currentTime || 0) - base);
                                if (Math.abs((alt.currentTime || 0) - relTarget) > 0.45 && alt.seekable && alt.seekable.length > 0 && relTarget <= alt.seekable.end(alt.seekable.length - 1)) {
                                    try { alt.currentTime = relTarget; } catch (_) {}
                                }
                            }
                        };
                        v.onplay = function() {
                            let btn = document.getElementById('theatre-play-btn');
                            if (btn) btn.classList.add('is-playing');
                            let r = document.getElementById('fastmojo-theatre-root');
                            if (r) r.classList.remove('hud-hidden');
                            let alt = document.getElementById('theatre-alt-audio');
                            if (window.__fma_has_alt && alt && alt.getAttribute('src')) {
                                alt.playbackRate = v.playbackRate || 1.0;
                                alt.play().catch(function(){});
                            }
                        };
                        v.onpause = function() {
                            let btn = document.getElementById('theatre-play-btn');
                            if (btn) btn.classList.remove('is-playing');
                            let r = document.getElementById('fastmojo-theatre-root');
                            if (r) r.classList.remove('hud-hidden');
                            let alt = document.getElementById('theatre-alt-audio');
                            if (alt) alt.pause();
                        };
                        v.onseeked = function() {
                            let alt = document.getElementById('theatre-alt-audio');
                            if (window.__fma_has_alt && alt && alt.getAttribute('src') && isFinite(v.currentTime)) {
                                let base = window.__fma_alt_start_sec || 0;
                                let relTarget = Math.max(0, (v.currentTime || 0) - base);
                                if (v.currentTime >= base && alt.seekable && alt.seekable.length > 0 && relTarget <= alt.seekable.end(alt.seekable.length - 1)) {
                                    try { alt.currentTime = relTarget; } catch (_) {}
                                }
                            }
                        };
                        v.onratechange = function() {
                            let alt = document.getElementById('theatre-alt-audio');
                            if (alt) alt.playbackRate = v.playbackRate || 1.0;
                        };
                        if (v.readyState >= 1) updateMeta();
                        this.bindScrubber();
                        this.bindGestures();
                    }
                };

window.__fastmojo_player_mount = function() {
                window.__fastmojo_player.bindVideo();

                // Auto-hide HUD on inactivity
                let root = document.getElementById('fastmojo-theatre-root');
                if (root) {
                    let hideTimer = null;
                    let resetTimer = function() {
                        root.classList.remove('hud-hidden');
                        clearTimeout(hideTimer);
                        let v = document.querySelector('.player-video');
                        if (v && !v.paused && !root.classList.contains('is-locked')) {
                            hideTimer = setTimeout(function() {
                                root.classList.add('hud-hidden');
                            }, 2500);
                        }
                    };
                    root.onmousemove = resetTimer;
                    root.onclick = resetTimer;
                    resetTimer();

                    let updateFs = function() {
                        let isFs = !!(document.fullscreenElement || document.webkitFullscreenElement || document.mozFullScreenElement);
                        let r = document.getElementById('fastmojo-theatre-root');
                        if (r) {
                            if (isFs) {
                                r.classList.add('is-fullscreen');
                                r.classList.add('is-expanded');
                            } else {
                                r.classList.remove('is-fullscreen');
                                r.classList.remove('is-expanded');
                            }
                        }
                        let bar = document.getElementById('theatre-status-meta-bar');
                        if (bar) {
                            bar.style.display = isFs ? 'none' : 'flex';
                        }
                    };
                    document.addEventListener('fullscreenchange', updateFs);
                    document.addEventListener('webkitfullscreenchange', updateFs);
                    document.addEventListener('mozfullscreenchange', updateFs);
                    window.addEventListener('resize', updateFs);
                    updateFs();
                }

};
