// FastMojoApp global music / MediaSession bridge (moved out of music_player.rs)
// Checked in CI with: node --check frontend/assets/music_engine.js

window.__fma_music_bind = function(send) {
                if (!window.__fma_music_bridge_bound) {
                    window.__fma_music_bridge_bound = true;
                    window.__fma_music = {
                        ctx: null,
                        gain: null,
                        src: null,
                        el: null,
                        hasNative: function() {
                            return !!(window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function');
                        },
                        postNative: function(payload) {
                            try {
                                window.FastMojoNative.postMessage(JSON.stringify(payload));
                            } catch (_) {}
                        },
                        ensureAudio: function() {
                            const a = document.getElementById('fma-global-audio');
                            if (!a) return null;
                            return a;
                        },
                        setVolume: function(pct) {
                            if (this.hasNative()) {
                                this.postNative({ type: 'native_audio', action: 'volume', volume: Number(pct) });
                                return;
                            }
                            const a = this.ensureAudio();
                            if (!a) return;
                            const val = Math.max(0, Math.min(200, pct)) / 100.0;
                            if (val > 1.0 && !this.ctx && (window.AudioContext || window.webkitAudioContext)) {
                                try {
                                    const AC = window.AudioContext || window.webkitAudioContext;
                                    this.ctx = new AC();
                                    this.src = this.ctx.createMediaElementSource(a);
                                    this.gain = this.ctx.createGain();
                                    this.src.connect(this.gain);
                                    this.gain.connect(this.ctx.destination);
                                    this.el = a;
                                } catch (_) {}
                            }
                            if (this.gain && this.el === a) {
                                this.gain.gain.value = val;
                                if (this.ctx && this.ctx.state === 'suspended') {
                                    this.ctx.resume().catch(function(){});
                                }
                            } else {
                                a.volume = Math.min(1.0, val);
                            }
                        },
                        toggle: function() {
                            if (this.hasNative()) {
                                this.postNative({ type: 'native_audio', action: 'toggle' });
                                return;
                            }
                            const a = this.ensureAudio();
                            if (!a) return;
                            if (a.paused) a.play().catch(function(){});
                            else a.pause();
                        },
                        play: function() {
                            if (this.hasNative()) {
                                this.postNative({ type: 'native_audio', action: 'play' });
                                return;
                            }
                            const a = this.ensureAudio();
                            if (a) a.play().catch(function(){});
                        },
                        pause: function() {
                            if (this.hasNative()) {
                                this.postNative({ type: 'native_audio', action: 'pause' });
                                return;
                            }
                            const a = this.ensureAudio();
                            if (a) a.pause();
                        },
                        seek: function(sec) {
                            if (this.hasNative()) {
                                this.postNative({ type: 'native_audio', action: 'seek', positionMs: Math.max(0, Math.round(Number(sec || 0) * 1000)) });
                                return;
                            }
                            const a = this.ensureAudio();
                            if (a && isFinite(sec)) a.currentTime = Math.max(0, sec);
                        },
                        pickOutput: async function() {
                            const a = this.ensureAudio();
                            if (a && a.remote && typeof a.remote.prompt === 'function') {
                                try { await a.remote.prompt(); return 'OK'; } catch (_) { return 'CANCEL'; }
                            }
                            return 'NO_REMOTE';
                        }
                    };
                    window.__fma_music_cmd = function(cmd, posSec) {
                        if (cmd === 'play') window.__fma_music.play();
                        else if (cmd === 'pause') window.__fma_music.pause();
                        else if (cmd === 'toggle') window.__fma_music.toggle();
                        else if (cmd === 'seek') window.__fma_music.seek(Number(posSec || 0));
                        else if (cmd === 'next' || cmd === 'prev' || cmd === 'stop') {
                            send(cmd);
                        }
                    };
                    window.__fma_music_native_sync = function(raw) {
                        try {
                            const s = typeof raw === 'string' ? raw : JSON.stringify(raw);
                            send('sync:' + s);
                        } catch (_) {}
                    };
                    if ('mediaSession' in navigator) {
                        try {
                            navigator.mediaSession.setActionHandler('play', function() { window.__fma_music.play(); });
                            navigator.mediaSession.setActionHandler('pause', function() { window.__fma_music.pause(); });
                            navigator.mediaSession.setActionHandler('previoustrack', function() { send('prev'); });
                            navigator.mediaSession.setActionHandler('nexttrack', function() { send('next'); });
                            navigator.mediaSession.setActionHandler('seekto', function(d) {
                                if (d && typeof d.seekTime === 'number') window.__fma_music.seek(d.seekTime);
                            });
                        } catch (_) {}
                    }
                }
};
