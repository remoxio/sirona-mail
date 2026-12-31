// The reader's page: each mail is written in as a document of its own, under the policy the page came with.
// No script of a mail's runs; what is here is the app's.
window.sirona = (() => {
  const SCHEME = /^(https?|mailto):/i;
  let mail, printed, zoom = 1, fitted, top = null, due = false, hovered = null, selected = false;

  const tell = (kind, more) => gpuiWeb(JSON.stringify({ kind, mail, ...more }));
  const root = () => document.documentElement;
  const scaled = (by) => root().style.setProperty('zoom', by, 'important');

  // A mail wider than the pane is drawn smaller, down to a limit; zooming in from there scrolls sideways.
  function fit() {
    due = false;
    if (printed) return;
    const at = top ?? scrollY;
    scaled(1);
    const page = document.scrollingElement;
    const factor = page.scrollWidth > page.clientWidth + 1 ? Math.max(.4, page.clientWidth / page.scrollWidth) : 1;
    scaled(zoom * factor);
    scrollTo({ top: at, behavior: 'instant' });
    if (fitted !== factor + ' ' + innerWidth) {
      fitted = factor + ' ' + innerWidth;
      tell('fit', { fit: factor, width: innerWidth });
    }
  }

  function refit() {
    if (!due) requestAnimationFrame(fit);
    due = true;
  }

  // The app's theme decides, not the system's.
  function themed(media, dark) {
    return media.replace(/\(\s*prefers-color-scheme\s*:\s*(dark|light)\s*\)/gi, (_, wanted) =>
      (wanted.toLowerCase() === 'dark') === dark ? '(min-width: 0px)' : '(max-width: 0px)');
  }

  function theme(rules, dark) {
    for (const rule of rules) {
      if (rule.media) rule.media.mediaText = themed(rule.media.mediaText, dark);
      if (rule.cssRules) theme(rule.cssRules, dark);
    }
  }

  const link = (event) => event.target.closest?.('a[href], area[href]');
  const address = (a) => (a.getAttribute('href') || '').trim();

  function clicked(event) {
    const a = link(event);
    if (!a || event.button > 1) return;
    event.preventDefault();
    const url = address(a);
    if (url.startsWith('#')) {
      const name = decodeURIComponent(url.slice(1));
      (document.getElementById(name) || document.getElementsByName(name)[0])?.scrollIntoView();
    } else if (SCHEME.test(url) && getSelection().isCollapsed) {
      tell('link', { url, text: a.textContent });
    }
  }

  function hover(event) {
    const a = event.type === 'mouseover' && link(event);
    const url = a && SCHEME.test(address(a)) ? address(a) : null;
    if (url !== hovered) tell('hover', { url: hovered = url });
  }

  // Opening a document drops the listeners of the one before.
  function listen() {
    const on = (target, names, run, options) =>
      names.split(' ').forEach((name) => target.addEventListener(name, run, options));
    on(document, 'click auxclick', clicked);
    on(document, 'mouseover mouseout', hover);
    on(document, 'submit', (event) => event.preventDefault());
    on(document, 'load', refit, true);
    on(document, 'selectionchange', () => {
      const some = !getSelection().isCollapsed;
      if (some !== selected) tell('selected', { some: selected = some });
    });
    on(document, 'securitypolicyviolation', (event) => {
      if (/^http/.test(event.blockedURI) && event.effectiveDirective === 'img-src') tell('blocked');
    });
    on(window, 'resize', refit);
    on(window, 'load', () => { refit(); tell('loaded'); });
    on(window, 'scroll', () => tell('scroll', { top: scrollY }));
    // The place to come back to is held while pictures arrive, until the reader moves.
    on(window, 'wheel keydown mousedown', () => { top = null; });
    on(window, 'wheel', (event) => {
      if (!event.ctrlKey && !event.metaKey) return;
      event.preventDefault();
      tell('zoom', { up: event.deltaY < 0 });
    }, { passive: false });
  }

  return {
    open(id, html, look) {
      ({ zoom, top, printed } = look);
      [mail, fitted, hovered, selected] = [id, null, null, false];
      const dark = look.dark && html.includes('prefers-color-scheme');
      const [back, text, scheme] = dark ? ['#1f1f1f', '#e8e8e8', 'dark'] : ['#fff', '#000', 'light'];
      document.open();
      listen();
      const inset = printed ? '' : 'padding: 6px !important; box-sizing: border-box !important;';
      // Gmail's default mail font.
      document.write(`<!DOCTYPE html><style>html { background: ${back}; color: ${text};
        font: 13px/1.5 Arial, Helvetica, sans-serif; color-scheme: ${scheme} !important; scrollbar-width: thin; scrollbar-color: #9a9a9a transparent; ${inset} }</style>${html}`);
      document.close();
      requestAnimationFrame(() => requestAnimationFrame(() => tell('shown')));
      for (const sheet of document.styleSheets) {
        // A linked one is refused, and so are its rules.
        if (sheet.href) continue;
        sheet.media.mediaText = themed(sheet.media.mediaText, dark);
        theme(sheet.cssRules, dark);
      }
      document.querySelectorAll('source[media]').forEach((source) => { source.media = themed(source.media, dark); });
      fit();
    },
    scroll(to) {
      scrollTo({ top: to, behavior: 'instant' });
    },
    zoom(to) {
      zoom = to;
      fit();
    },
  };
})();
