// Frontend of Markdown Reader.
//
// The Rust side serves this page and a small API:
//   /api/current            the document to show when the page starts
//   /api/doc?path=&base=    a document: rendered HTML (Markdown) or source (diagrams)
//   /api/asset?path=&base=  a local image referenced by a Markdown document
// Messages to Rust go through window.ipc.postMessage (file dialog, links, theme).

(() => {
  'use strict';

  const THEME_KEY = 'markdownreader.theme';
  const KIND_LABELS = { markdown: 'Markdown', mermaid: 'Mermaid', d2: 'D2' };
  // D2 theme identifiers: 0 is the default light theme, 200 is "Dark Mauve".
  const D2_THEMES = { dark: 200, light: 0 };
  const MAX_CACHED_DIAGRAMS = 200;

  const root = document.documentElement;

  // ---------- Theme (applied immediately, before the first paint) ----------

  // Night mode is the default; only an explicit earlier choice selects the light theme.
  function savedTheme() {
    try {
      return localStorage.getItem(THEME_KEY) === 'light' ? 'light' : 'dark';
    } catch {
      return 'dark';
    }
  }

  let theme = savedTheme();
  root.dataset.theme = theme;

  function post(message) {
    if (window.ipc) window.ipc.postMessage(JSON.stringify(message));
  }

  // ---------- State ----------

  let ui = null; // Element references, set when the DOM is ready.
  let current = null; // The document on screen: { path, name, kind, ... }.
  let loadCount = 0; // Identifies the latest load, to drop the results of older ones.
  const backStack = []; // Documents left by following a link: { path, scroll }.

  // Each diagram holder element maps to { kind, source, job }.
  const diagrams = new WeakMap();
  const svgCache = new Map(); // "theme\nkind\nsource" -> SVG text
  let renderQueue = Promise.resolve(); // Diagram renders run one at a time.
  let diagramCount = 0;

  // Pan and zoom of a diagram file. `fitted` is true until the user moves it.
  const view = { scale: 1, x: 0, y: 0, fitted: true };

  // ---------- Loading documents ----------

  function query(params) {
    return Object.entries(params)
      .filter(([, value]) => value !== undefined && value !== null)
      .map(([key, value]) => `${key}=${encodeURIComponent(value)}`)
      .join('&');
  }

  async function api(endpoint, params = {}) {
    const response = await fetch(`/api/${endpoint}?${query(params)}`);
    const body = await response.json();
    if (!response.ok) throw new Error(body.error || `Erreur ${response.status}`);
    return body;
  }

  // Options: base (document a relative path is resolved against), anchor,
  // history (false to leave the back stack alone), scroll, reload.
  async function open(path, options = {}) {
    const load = ++loadCount;
    let doc;
    try {
      doc = await api('doc', { path, base: options.base });
    } catch (error) {
      if (load === loadCount) showError(error.message);
      return;
    }
    if (load !== loadCount) return;

    if (current && current.path !== doc.path && options.history !== false) {
      backStack.push({ path: current.path, scroll: ui.viewport.scrollTop });
    }
    hideError();
    show(doc, options);
  }

  function show(doc, options) {
    const samePath = current !== null && current.path === doc.path;
    current = doc;

    ui.empty.hidden = true;
    ui.back.hidden = backStack.length === 0;
    ui.docName.textContent = doc.name;
    ui.docName.title = doc.path;
    ui.docKind.textContent = KIND_LABELS[doc.kind] || doc.kind;
    ui.docKind.hidden = false;
    document.title = doc.name;

    if (doc.kind === 'markdown') {
      showMarkdown(doc, options, samePath);
    } else {
      showDiagramFile(doc, options, samePath);
    }
  }

  function showMarkdown(doc, options, samePath) {
    const scroll = options.scroll ?? (options.reload && samePath ? ui.viewport.scrollTop : 0);

    // A template is inert: images do not start loading before their URLs are fixed.
    const template = document.createElement('template');
    template.innerHTML = doc.html;
    const fragment = template.content;

    for (const image of fragment.querySelectorAll('img[src]')) {
      const source = image.getAttribute('src');
      if (/^(https?:|data:|blob:)/i.test(source)) continue;
      image.setAttribute('src', `/api/asset?${query({ path: localPath(source), base: doc.path })}`);
    }

    const holders = [];
    for (const block of fragment.querySelectorAll('pre.diagram-src')) {
      const holder = document.createElement('figure');
      holder.className = 'diagram';
      diagrams.set(holder, { kind: block.dataset.kind, source: block.textContent, job: 0 });
      block.replaceWith(holder);
      holders.push(holder);
    }

    ui.stage.hidden = true;
    ui.content.hidden = false;
    ui.viewport.style.overflow = '';
    ui.content.replaceChildren(fragment);

    if (window.hljs) {
      for (const code of ui.content.querySelectorAll('pre > code[class*="language-"]')) {
        try {
          window.hljs.highlightElement(code);
        } catch {
          // Unknown language: the block stays as plain text.
        }
      }
    }

    for (const holder of holders) renderDiagram(holder);

    ui.viewport.scrollTop = scroll;
    if (options.anchor) scrollToAnchor(options.anchor);
  }

  function showDiagramFile(doc, options, samePath) {
    ui.content.hidden = true;
    ui.content.replaceChildren();
    ui.stage.hidden = false;
    ui.viewport.style.overflow = 'hidden';
    ui.viewport.scrollTop = 0;

    if (!(options.reload && samePath)) view.fitted = true;
    diagrams.set(ui.canvas, { kind: doc.kind, source: doc.source, job: 0 });
    renderDiagram(ui.canvas);
  }

  // Turns an image or link target written in a document into a file path.
  function localPath(target) {
    const path = target.replace(/^file:\/\/\/?/i, '');
    try {
      return decodeURIComponent(path);
    } catch {
      return path;
    }
  }

  function reload() {
    if (current) open(current.path, { history: false, reload: true });
  }

  function goBack() {
    const previous = backStack.pop();
    if (previous) open(previous.path, { history: false, scroll: previous.scroll });
  }

  let changeTimer = 0;
  // Called by Rust when the displayed file changes on disk. Editors often
  // write a file in several steps, so wait for the burst to end.
  function fileChanged() {
    clearTimeout(changeTimer);
    changeTimer = setTimeout(reload, 150);
  }

  // ---------- Diagrams ----------

  function loadScript(source) {
    return new Promise((resolve, reject) => {
      const script = document.createElement('script');
      script.src = source;
      script.onload = resolve;
      script.onerror = () => reject(new Error(`Chargement impossible : ${source}`));
      document.head.append(script);
    });
  }

  // Both renderers are large, so each one loads the first time it is needed.
  let mermaidLoading = null;
  let d2Loading = null;

  async function renderMermaid(source) {
    mermaidLoading ??= loadScript('vendor/mermaid.min.js');
    await mermaidLoading;
    const mermaid = window.mermaid;
    mermaid.initialize({
      startOnLoad: false,
      securityLevel: 'strict',
      theme: theme === 'dark' ? 'dark' : 'default',
    });
    const id = `reader-diagram-${++diagramCount}`;
    try {
      const { svg } = await mermaid.render(id, source);
      return svg;
    } finally {
      // Mermaid can leave its temporary elements behind when a render fails.
      document.getElementById(id)?.remove();
      document.getElementById(`d${id}`)?.remove();
    }
  }

  async function renderD2(source) {
    d2Loading ??= import('./vendor/d2.js').then((module) => new module.D2());
    const d2 = await d2Loading;
    try {
      return await d2.renderSVG(source, {
        themeID: D2_THEMES[theme],
        pad: 24,
        noXMLTag: true,
        salt: `reader-${++diagramCount}`,
      });
    } catch (error) {
      throw new Error(d2ErrorMessage(error));
    }
  }

  // D2 reports compile errors as a JSON list of { range, errmsg }.
  function d2ErrorMessage(error) {
    const message = String((error && error.message) || error);
    try {
      const items = JSON.parse(message);
      if (Array.isArray(items)) {
        return items.map((item) => item.errmsg || JSON.stringify(item)).join('\n');
      }
    } catch {
      // Not JSON: show the message as it is.
    }
    return message;
  }

  function cacheKey(entry) {
    return `${theme}\n${entry.kind}\n${entry.source}`;
  }

  // Renders the diagram of a holder for the current theme. An already rendered
  // diagram is reused at once, which keeps reloads and theme changes flicker-free.
  function renderDiagram(holder) {
    const entry = diagrams.get(holder);
    if (!entry) return;
    const job = ++entry.job;
    const key = cacheKey(entry);

    const cached = svgCache.get(key);
    if (cached !== undefined) {
      mountSvg(holder, cached);
      return;
    }
    if (!holder.querySelector('svg')) {
      holder.innerHTML = '<p class="diagram-pending">Rendu du diagramme…</p>';
    }

    renderQueue = renderQueue.then(async () => {
      if (entry.job !== job) return; // Replaced by a newer render of this holder.
      try {
        let svg = svgCache.get(key);
        if (svg === undefined) {
          svg = await (entry.kind === 'd2' ? renderD2(entry.source) : renderMermaid(entry.source));
          if (svgCache.size >= MAX_CACHED_DIAGRAMS) svgCache.clear();
          svgCache.set(key, svg);
        }
        if (entry.job === job) mountSvg(holder, svg);
      } catch (error) {
        if (entry.job === job) mountError(holder, entry.kind, error);
      }
    });
  }

  function mountSvg(holder, svgText) {
    holder.innerHTML = svgText;
    const svg = holder.querySelector('svg');
    if (!svg) {
      mountError(holder, diagrams.get(holder)?.kind, new Error('Le rendu est vide.'));
      return;
    }
    // Give the SVG its natural size; the stylesheet then scales it to fit.
    const box = svg.viewBox.baseVal;
    if (box && box.width > 0 && box.height > 0) {
      svg.setAttribute('width', box.width);
      svg.setAttribute('height', box.height);
    }
    svg.style.maxWidth = '';
    if (holder === ui.canvas) placeCanvas();
  }

  function mountError(holder, kind, error) {
    const box = document.createElement('div');
    box.className = 'diagram-error';
    const title = document.createElement('div');
    title.className = 'diagram-error-title';
    title.textContent = `Erreur ${KIND_LABELS[kind] || 'de diagramme'}`;
    const details = document.createElement('div');
    details.className = 'diagram-error-details';
    details.textContent = String((error && error.message) || error);
    box.append(title, details);
    holder.replaceChildren(box);
    if (holder === ui.canvas) {
      view.fitted = true;
      placeCanvas();
    }
  }

  function renderAllDiagrams() {
    for (const holder of ui.content.querySelectorAll('.diagram')) renderDiagram(holder);
    if (!ui.stage.hidden) renderDiagram(ui.canvas);
  }

  // ---------- Pan and zoom of diagram files ----------

  function applyView() {
    ui.canvas.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.scale})`;
  }

  function fitView() {
    const margin = 32;
    const width = ui.canvas.offsetWidth;
    const height = ui.canvas.offsetHeight;
    const availableWidth = ui.stage.clientWidth;
    const availableHeight = ui.stage.clientHeight;
    if (!width || !height || !availableWidth || !availableHeight) return;

    // Error messages keep their size; diagrams may grow a little to fill the window.
    const limit = ui.canvas.querySelector('svg') ? 1.5 : 1;
    view.scale = Math.min(
      (availableWidth - 2 * margin) / width,
      (availableHeight - 2 * margin) / height,
      limit,
    );
    view.x = (availableWidth - width * view.scale) / 2;
    view.y = (availableHeight - height * view.scale) / 2;
    view.fitted = true;
    applyView();
  }

  function placeCanvas() {
    if (view.fitted) fitView();
    else applyView();
  }

  function zoomAt(clientX, clientY, factor) {
    const bounds = ui.stage.getBoundingClientRect();
    const pointX = clientX - bounds.left;
    const pointY = clientY - bounds.top;
    const scale = Math.min(Math.max(view.scale * factor, 0.05), 20);
    const ratio = scale / view.scale;
    view.x = pointX - (pointX - view.x) * ratio;
    view.y = pointY - (pointY - view.y) * ratio;
    view.scale = scale;
    view.fitted = false;
    applyView();
  }

  function setUpStage() {
    ui.stage.addEventListener(
      'wheel',
      (event) => {
        event.preventDefault();
        zoomAt(event.clientX, event.clientY, Math.exp(-event.deltaY * 0.0015));
      },
      { passive: false },
    );

    let drag = null;
    ui.stage.addEventListener('pointerdown', (event) => {
      if (event.button !== 0 || event.target.closest('.diagram-error')) return;
      drag = { x: event.clientX, y: event.clientY };
      ui.stage.setPointerCapture(event.pointerId);
      ui.stage.classList.add('dragging');
    });
    ui.stage.addEventListener('pointermove', (event) => {
      if (!drag) return;
      view.x += event.clientX - drag.x;
      view.y += event.clientY - drag.y;
      view.fitted = false;
      drag = { x: event.clientX, y: event.clientY };
      applyView();
    });
    const endDrag = () => {
      drag = null;
      ui.stage.classList.remove('dragging');
    };
    ui.stage.addEventListener('pointerup', endDrag);
    ui.stage.addEventListener('pointercancel', endDrag);
    ui.stage.addEventListener('dblclick', fitView);

    window.addEventListener('resize', () => {
      if (!ui.stage.hidden && view.fitted) fitView();
    });
  }

  // ---------- Links ----------

  function scrollToAnchor(anchor) {
    let id = anchor;
    try {
      id = decodeURIComponent(anchor);
    } catch {
      // Keep the raw anchor.
    }
    const target =
      ui.content.querySelector(`#${CSS.escape(id)}`) || ui.content.querySelector(`[name="${CSS.escape(id)}"]`);
    if (target) target.scrollIntoView();
  }

  function followLink(event) {
    const link = event.target.closest('a[href]');
    if (!link) return;
    event.preventDefault();

    const href = link.getAttribute('href');
    if (href.startsWith('#')) {
      scrollToAnchor(href.slice(1));
      return;
    }
    if (/^(https?:|mailto:)/i.test(href)) {
      post({ cmd: 'external', url: href });
      return;
    }
    // Other schemes (javascript:, ...) are ignored. A single letter is a Windows drive.
    if (/^[a-z][a-z0-9+.-]+:/i.test(href) && !/^file:/i.test(href)) return;

    const [target, anchor] = href.split('#');
    open(localPath(target), { base: current.path, anchor });
  }

  // ---------- Theme switch ----------

  function describeThemeButton() {
    const label = theme === 'dark' ? 'Passer en mode clair' : 'Passer en mode nuit';
    ui.theme.title = label;
    ui.theme.setAttribute('aria-label', label);
  }

  function toggleTheme() {
    theme = theme === 'dark' ? 'light' : 'dark';
    root.dataset.theme = theme;
    try {
      localStorage.setItem(THEME_KEY, theme);
    } catch {
      // The choice simply does not persist.
    }
    post({ cmd: 'theme', dark: theme === 'dark' });
    describeThemeButton();
    renderAllDiagrams();
  }

  // ---------- Errors ----------

  function showError(message) {
    ui.error.textContent = message;
    ui.error.hidden = false;
  }

  function hideError() {
    ui.error.hidden = true;
  }

  // ---------- Start ----------

  function start() {
    const byId = (id) => document.getElementById(id);
    ui = {
      back: byId('back'),
      open: byId('open'),
      openEmpty: byId('open-empty'),
      docName: byId('doc-name'),
      docKind: byId('doc-kind'),
      theme: byId('theme'),
      viewport: byId('viewport'),
      empty: byId('empty'),
      content: byId('content'),
      stage: byId('stage'),
      canvas: byId('canvas'),
      error: byId('error'),
    };

    const openDialog = () => post({ cmd: 'open-dialog' });
    ui.open.addEventListener('click', openDialog);
    ui.openEmpty.addEventListener('click', openDialog);
    ui.back.addEventListener('click', goBack);
    ui.theme.addEventListener('click', toggleTheme);
    ui.error.addEventListener('click', hideError);
    ui.content.addEventListener('click', followLink);
    setUpStage();

    window.addEventListener('keydown', (event) => {
      if (event.ctrlKey && !event.altKey && event.key.toLowerCase() === 'o') {
        event.preventDefault();
        openDialog();
      } else if (event.altKey && event.key === 'ArrowLeft') {
        event.preventDefault();
        goBack();
      }
    });

    describeThemeButton();
    post({ cmd: 'theme', dark: theme === 'dark' });

    api('current')
      .then(({ path }) => {
        if (path) open(path);
      })
      .catch((error) => showError(error.message));
  }

  window.reader = { open: (path) => open(path), fileChanged };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', start);
  } else {
    start();
  }
})();
