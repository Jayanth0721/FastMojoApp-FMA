(function () {
  if (window.__fastmojo_motion) return;

  function prefersReducedMotion() {
    return (
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    );
  }

  function hasAnime() {
    return !prefersReducedMotion() && typeof window.anime === "function";
  }

  function clearInlineStyles(targets) {
    if (!targets) return;
    const list =
      typeof targets === "string"
        ? document.querySelectorAll(targets)
        : targets.length !== undefined
          ? targets
          : [targets];
    for (let i = 0; i < list.length; i++) {
      const el = list[i];
      if (el && el.style) {
        el.style.transform = "";
        el.style.opacity = "";
      }
    }
  }

  function afterRender(fn) {
    if (typeof requestAnimationFrame !== "function") {
      fn();
      return;
    }
    requestAnimationFrame(function () {
      requestAnimationFrame(fn);
    });
  }

  window.__fastmojo_motion = {
    heroSequence: function () {
      afterRender(function () {
        if (!hasAnime()) return;
        const heroEls = document.querySelectorAll(
          ".welcome-hero-copy h1, .welcome-hero-copy p"
        );
        const logoBox = document.querySelector(".hero-logo-showcase");
        const cards = document.querySelectorAll(".quick-action-card");
        if (!heroEls.length && !cards.length) return;

        window.anime.remove(heroEls);
        window.anime.remove(cards);
        if (logoBox) window.anime.remove(logoBox);

        const tl = window.anime.timeline({
          autoplay: true,
        });

        if (heroEls.length) {
          tl.add({
            targets: heroEls,
            translateY: [14, 0],
            opacity: [0, 1],
            duration: 380,
            delay: window.anime.stagger(55),
            easing: "easeOutCubic",
            complete: function () {
              clearInlineStyles(heroEls);
            },
          });
        }

        if (logoBox) {
          tl.add(
            {
              targets: logoBox,
              scale: [0.9, 1],
              opacity: [0, 1],
              duration: 520,
              easing: "spring(1, 85, 13, 0)",
              complete: function () {
                clearInlineStyles(logoBox);
              },
            },
            heroEls.length ? "-=300" : 0
          );
        }

        if (cards.length) {
          tl.add(
            {
              targets: cards,
              translateY: [16, 0],
              opacity: [0, 1],
              duration: 380,
              delay: window.anime.stagger(48),
              easing: "easeOutCubic",
              complete: function () {
                clearInlineStyles(cards);
              },
            },
            "-=340"
          );
        }
      });
    },

    staggerCards: function (selector, maxItems) {
      afterRender(function () {
        if (!hasAnime()) return;
        const all = Array.prototype.slice.call(
          document.querySelectorAll(selector)
        );
        if (!all.length) return;
        const limit = maxItems || 28;
        const targets = all.slice(0, limit);
        window.anime.remove(targets);
        window.anime({
          targets: targets,
          translateY: [14, 0],
          opacity: [0, 1],
          duration: 340,
          delay: window.anime.stagger(26, { start: 10 }),
          easing: "easeOutCubic",
          complete: function () {
            clearInlineStyles(targets);
          },
        });
      });
    },

    drawKnowledgeGraph: function () {
      afterRender(function () {
        if (!hasAnime()) return;
        const edges = document.querySelectorAll(
          ".knowledge-graph-svg .graph-edge-line"
        );
        const nodes = document.querySelectorAll(
          ".knowledge-graph-svg .graph-node-group"
        );
        if (!edges.length && !nodes.length) return;

        window.anime.remove(edges);
        window.anime.remove(nodes);

        const tl = window.anime.timeline({ autoplay: true });
        if (edges.length) {
          tl.add({
            targets: edges,
            strokeDashoffset: [window.anime.setDashoffset, 0],
            opacity: [0, 1],
            duration: 520,
            delay: window.anime.stagger(35),
            easing: "easeOutExpo",
          });
        }
        if (nodes.length) {
          tl.add(
            {
              targets: nodes,
              scale: [0.78, 1],
              opacity: [0, 1],
              duration: 420,
              delay: window.anime.stagger(28),
              easing: "spring(1, 90, 14, 0)",
              complete: function () {
                clearInlineStyles(nodes);
              },
            },
            edges.length ? "-=340" : 0
          );
        }
      });
    },

    springDrawerRight: function () {
      afterRender(function () {
        if (!hasAnime()) return;
        const panel = document.querySelector(".photo-info-panel");
        if (!panel) return;
        const tiles = panel.querySelectorAll(".photo-info-action-tile");
        window.anime.remove(panel);
        window.anime.remove(tiles);

        window.anime({
          targets: panel,
          translateX: [36, 0],
          opacity: [0, 1],
          duration: 420,
          easing: "spring(1, 92, 16, 0)",
          complete: function () {
            clearInlineStyles(panel);
          },
        });
        if (tiles.length) {
          window.anime({
            targets: tiles,
            translateY: [10, 0],
            opacity: [0, 1],
            duration: 320,
            delay: window.anime.stagger(32, { start: 60 }),
            easing: "easeOutCubic",
            complete: function () {
              clearInlineStyles(tiles);
            },
          });
        }
      });
    },

    springInfoSheetUp: function () {
      afterRender(function () {
        if (!hasAnime()) return;
        const sheet = document.querySelector(".gv-info-sheet");
        if (!sheet) return;
        window.anime.remove(sheet);
        window.anime({
          targets: sheet,
          translateY: ["100dvh", 0],
          opacity: [0, 1],
          duration: 420,
          easing: "spring(1, 92, 16, 0)",
          complete: function () {
            clearInlineStyles(sheet);
          },
        });
      });
    },

    springShareModal: function () {
      afterRender(function () {
        if (!hasAnime()) return;
        const modal = document.querySelector(".photo-share-modal");
        if (!modal) return;
        const apps = modal.querySelectorAll(".share-app-tile");
        window.anime.remove(modal);
        window.anime.remove(apps);

        window.anime({
          targets: modal,
          scale: [0.94, 1],
          opacity: [0, 1],
          duration: 380,
          easing: "spring(1, 95, 16, 0)",
          complete: function () {
            clearInlineStyles(modal);
          },
        });
        if (apps.length) {
          window.anime({
            targets: apps,
            translateY: [12, 0],
            opacity: [0, 1],
            duration: 320,
            delay: window.anime.stagger(24, { start: 50 }),
            easing: "easeOutCubic",
            complete: function () {
              clearInlineStyles(apps);
            },
          });
        }
      });
    },

    popNewToasts: function () {
      afterRender(function () {
        if (!hasAnime()) return;
        const items = document.querySelectorAll(
          '.toast-item:not([data-motion-done="1"])'
        );
        if (!items.length) return;
        for (let i = 0; i < items.length; i++) {
          items[i].setAttribute("data-motion-done", "1");
        }
        window.anime({
          targets: items,
          translateY: [14, 0],
          scale: [0.95, 1],
          opacity: [0, 1],
          duration: 380,
          easing: "spring(1, 95, 14, 0)",
          complete: function () {
            clearInlineStyles(items);
          },
        });
      });
    },

    drawBlueprint: function (selector) {
      afterRender(function () {
        if (!hasAnime()) return;
        const scope = selector
          ? document.querySelectorAll(selector)
          : document.querySelectorAll(".blueprint-svg");
        if (!scope.length) return;

        for (let i = 0; i < scope.length; i++) {
          const root = scope[i];
          const lines = root.querySelectorAll(".bp-flow-line");
          const nodes = root.querySelectorAll(".bp-node");
          if (lines.length) {
            window.anime.remove(lines);
            window.anime({
              targets: lines,
              strokeDashoffset: [window.anime.setDashoffset, 0],
              opacity: [0, 1],
              duration: 580,
              delay: window.anime.stagger(80),
              easing: "easeOutExpo",
              complete: function () {
                clearInlineStyles(lines);
              },
            });
          }
          if (nodes.length) {
            window.anime.remove(nodes);
            window.anime({
              targets: nodes,
              translateY: [8, 0],
              opacity: [0, 1],
              duration: 420,
              delay: window.anime.stagger(70, { start: 60 }),
              easing: "easeOutCubic",
              complete: function () {
                clearInlineStyles(nodes);
              },
            });
          }
        }
      });
    },
  };
})();
