/* FastMojoApp offline vector PDF.js viewer (Apache-2.0 pdfjs-dist@3.11.174).
 * Renders razor-sharp DPR-scaled vector pages lazily via IntersectionObserver.
 * Zero PNG stretching blur at any zoom level.
 */
(function () {
  let state = {
    doc: null,
    container: null,
    observer: null,
    zoom: 1.0,
    gen: 0,
    rendered: new Map(), // pageNum -> renderedZoom
    tasks: new Map(),    // pageNum -> RenderTask
  };

  function cancelAll() {
    state.gen += 1;
    state.tasks.forEach((task) => {
      try { task.cancel(); } catch (_) {}
    });
    state.tasks.clear();
    if (state.observer) {
      try { state.observer.disconnect(); } catch (_) {}
      state.observer = null;
    }
  }

  function destroy() {
    cancelAll();
    if (state.doc) {
      try { state.doc.destroy(); } catch (_) {}
      state.doc = null;
    }
    state.rendered.clear();
    if (state.container) {
      state.container.innerHTML = "";
      state.container = null;
    }
  }

  async function renderPage(pageNum, gen) {
    if (!state.doc || !state.container || state.gen !== gen) return;
    const targetZoom = state.zoom;
    if (state.rendered.get(pageNum) === targetZoom) return;
    const wrap = document.getElementById("gdoc-pdfp-" + pageNum);
    if (!wrap) return;
    const canvas = wrap.querySelector("canvas");
    if (!canvas) return;

    const prevTask = state.tasks.get(pageNum);
    if (prevTask) {
      try { prevTask.cancel(); } catch (_) {}
      state.tasks.delete(pageNum);
    }

    try {
      const page = await state.doc.getPage(pageNum);
      if (state.gen !== gen) return;
      const baseWidth = Math.max(240, Math.min(state.container.clientWidth - 24, 920));
      const vp1 = page.getViewport({ scale: 1.0 });
      const fitScale = baseWidth / vp1.width;
      const cssScale = fitScale * targetZoom;
      const dpr = Math.min(window.devicePixelRatio || 2, 3);
      const viewport = page.getViewport({ scale: cssScale });
      const hiViewport = page.getViewport({ scale: cssScale * dpr });

      canvas.width = Math.floor(hiViewport.width);
      canvas.height = Math.floor(hiViewport.height);
      canvas.style.width = Math.floor(viewport.width) + "px";
      canvas.style.height = Math.floor(viewport.height) + "px";

      const ctx = canvas.getContext("2d", { alpha: false });
      const task = page.render({ canvasContext: ctx, viewport: hiViewport });
      state.tasks.set(pageNum, task);
      await task.promise;
      if (state.gen === gen) {
        state.rendered.set(pageNum, targetZoom);
      }
    } catch (err) {
      if (!err || err.name !== "RenderingCancelledException") {
        // Ignore cancelled renders silently; real errors keep page placeholder visible.
      }
    } finally {
      state.tasks.delete(pageNum);
    }
  }

  function setupObserver(gen) {
    if (!state.container) return;
    if (state.observer) {
      try { state.observer.disconnect(); } catch (_) {}
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (state.gen !== gen) return;
        entries.forEach((entry) => {
          if (entry.isIntersecting) {
            const num = parseInt(entry.target.dataset.page || "0", 10);
            if (num > 0) renderPage(num, gen);
          }
        });
      },
      { root: state.container, rootMargin: "500px 0px", threshold: 0.01 }
    );
    state.observer = observer;
    state.container.querySelectorAll(".gdoc-pdf-page-wrap").forEach((el) => observer.observe(el));
  }

  async function mount(containerId, url, zoom) {
    destroy();
    const container = document.getElementById(containerId);
    if (!container || !window.pdfjsLib) return { ok: false, count: 0 };
    if (window.__fmaPdfWorkerUrl && window.pdfjsLib.GlobalWorkerOptions) {
      window.pdfjsLib.GlobalWorkerOptions.workerSrc = window.__fmaPdfWorkerUrl;
    }
    state.container = container;
    state.zoom = Math.max(0.5, Math.min(3.0, Number(zoom) || 1.0));
    const gen = ++state.gen;
    container.innerHTML = '<div class="gdoc-pdf-status">Loading vector PDF…</div>';

    try {
      const loadingTask = window.pdfjsLib.getDocument({
        url: url,
        disableAutoFetch: false,
        disableStream: false,
      });
      const doc = await loadingTask.promise;
      if (state.gen !== gen) {
        try { doc.destroy(); } catch (_) {}
        return { ok: false, count: 0 };
      }
      state.doc = doc;
      const total = doc.numPages || 0;
      const firstPage = await doc.getPage(1);
      const vp1 = firstPage.getViewport({ scale: 1.0 });
      const ratio = vp1.height / Math.max(1, vp1.width);
      const baseWidth = Math.max(240, Math.min(container.clientWidth - 24, 920));
      const estH = Math.floor(baseWidth * state.zoom * ratio);

      const frag = document.createDocumentFragment();
      for (let p = 1; p <= total; p++) {
        const wrap = document.createElement("div");
        wrap.id = "gdoc-pdfp-" + p;
        wrap.className = "gdoc-pdf-page-wrap";
        wrap.dataset.page = String(p);
        wrap.style.minHeight = estH + "px";

        const canvas = document.createElement("canvas");
        canvas.className = "gdoc-pdf-page";
        canvas.style.width = Math.floor(baseWidth * state.zoom) + "px";
        canvas.style.height = estH + "px";

        const chip = document.createElement("span");
        chip.className = "gdoc-pdf-page-chip";
        chip.textContent = p + " / " + total;

        wrap.appendChild(canvas);
        wrap.appendChild(chip);
        frag.appendChild(wrap);
      }
      container.innerHTML = "";
      container.appendChild(frag);
      setupObserver(gen);
      renderPage(1, gen);
      return { ok: true, count: total };
    } catch (err) {
      if (state.gen === gen && state.container) {
        state.container.innerHTML =
          '<div class="fs-quicklook-error"><p>Could not render PDF: ' +
          String((err && err.message) || err) +
          "</p></div>";
      }
      return { ok: false, count: 0 };
    }
  }

  function setZoom(newZoom) {
    const z = Math.max(0.5, Math.min(3.0, Number(newZoom) || 1.0));
    if (!state.doc || !state.container || Math.abs(z - state.zoom) < 0.01) return;
    state.zoom = z;
    state.rendered.clear();
    const gen = state.gen;
    state.tasks.forEach((task) => {
      try { task.cancel(); } catch (_) {}
    });
    state.tasks.clear();
    setupObserver(gen);
    // Immediately re-render pages currently near the viewport at crisp DPR resolution.
    const rootRect = state.container.getBoundingClientRect();
    state.container.querySelectorAll(".gdoc-pdf-page-wrap").forEach((el) => {
      const r = el.getBoundingClientRect();
      if (r.bottom >= rootRect.top - 500 && r.top <= rootRect.bottom + 500) {
        const num = parseInt(el.dataset.page || "0", 10);
        if (num > 0) renderPage(num, gen);
      }
    });
  }

  function goToPage(n) {
    const el = document.getElementById("gdoc-pdfp-" + n);
    if (el) el.scrollIntoView({ behavior: "smooth", block: "start" });
  }

  window.FastMojoPdfViewer = { mount, setZoom, goToPage, destroy };
})();
