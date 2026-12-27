// Runs in the sealed page's frame, in a world of its own that the page's script cannot reach.
// `sel`, `words`, the size and the answers are the old app's page-pointer.ts: pins made there
// must be found again.
(() => {
  const PICK = __PICK__, MARK = __MARK__, TRUSTED = __TRUSTED__;
  if (window === top || parent === top || parent.parent !== top) return;
  const send = (m) => webkit.messageHandlers.pin.postMessage(JSON.stringify(m));
  const box = (r) => ({ top: r.top, left: r.left, width: r.width, height: r.height });
  const words = (el) => {
    const r = document.createRange();
    r.selectNodeContents(el);
    const b = r.getBoundingClientRect();
    return box(b.width > 0 ? b : el.getBoundingClientRect());
  };
  function sel(el) {
    const s = [];
    for (let e = el; e && e.tagName !== "BODY" && e.tagName !== "HTML"; ) {
      if (e.id) {
        s.unshift("#" + CSS.escape(e.id));
        break;
      }
      const t = e.tagName.toLowerCase(), p = e.parentElement;
      const same = p ? [].filter.call(p.children, (c) => c.tagName === e.tagName) : [];
      s.unshift(same.length > 1 ? t + ":nth-of-type(" + (same.indexOf(e) + 1) + ")" : t);
      e = p;
    }
    return s.join(" > ") || "body";
  }
  const pointed = (el, how) => ({
    told: "point",
    for: how,
    selector: sel(el).toWellFormed(),
    words: (el.textContent || "").slice(0, 200).toWellFormed(),
    element: el.tagName.toLowerCase(),
    box: box(el.getBoundingClientRect()),
  });

  let asked = [];
  const last = {};
  const tell = (m) => {
    const s = JSON.stringify(m);
    if (last[m.told] === s) return;
    last[m.told] = s;
    send(m);
  };
  const where = () => {
    const at = Object.create(null);
    for (const selector of asked) {
      let el = null;
      try {
        el = document.querySelector(selector);
      } catch {}
      if (el) at[selector] = words(el);
    }
    tell({ told: "where", at });
  };
  const size = () => {
    const b = document.body, s = getComputedStyle(b);
    tell({ told: "size", height: Math.ceil(b.offsetHeight + parseFloat(s.marginTop) + parseFloat(s.marginBottom)) });
  };
  window.pin = {
    at(x, y, how) {
      const el = document.elementFromPoint(x, y);
      if (el) send(pointed(el, how));
    },
    watch(selectors) {
      asked = selectors;
      delete last.where;
      where();
    },
  };

  // However often the page changes, it is told at most once a frame.
  let due = 0, body = null;
  const ro = new ResizeObserver(() => soon());
  const soon = () => {
    due ||= setTimeout(() => {
      due = 0;
      if (document.body && document.body !== body) {
        if (body) ro.unobserve(body);
        body = document.body;
        ro.observe(body);
      }
      if (document.body) size();
      where();
    }, 16);
  };
  addEventListener("scroll", soon, true);
  addEventListener("resize", soon);
  addEventListener("load", soon, true);
  const start = () => {
    if (document.documentElement) {
      new MutationObserver(soon).observe(document.documentElement, {
        subtree: true,
        childList: true,
        attributes: true,
        characterData: true,
      });
    }
    soon();
  };
  if (document.readyState !== "loading") start();
  else addEventListener("DOMContentLoaded", start, { once: true });

  // The separate window marks what it is given, or takes the next click.
  let marked, before;
  const mark = (el) => {
    el.style.setProperty("outline", "3px solid #c15121", "important");
    el.style.setProperty("outline-offset", "2px", "important");
    el.scrollIntoView({ block: "center", inline: "nearest" });
  };
  if (MARK) {
    const run = () => {
      try {
        const el = document.querySelector(MARK);
        if (el) mark(el);
      } catch {}
    };
    if (document.readyState === "complete") run();
    else addEventListener("load", run, { once: true });
  }
  if (PICK) {
    const names = ["outline", "outline-offset"];
    addEventListener("click", (e) => {
      if (TRUSTED && !e.isTrusted) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      const el = e.target;
      if (!(el instanceof Element)) return;
      const named = (el.getAttribute("aria-label") || el.textContent || "")
        .replace(/[\u0000-\u001f\u007f-\u009f]/g, " ")
        .replace(/\s+/g, " ")
        .trim()
        .toWellFormed();
      send({ ...pointed(el, "pick"), words: [...named].slice(0, 64).join("") });
      if (marked)
        for (const [name, value, priority] of before)
          if (value) marked.style.setProperty(name, value, priority);
          else marked.style.removeProperty(name);
      marked = el;
      before = names.map((n) => [n, el.style.getPropertyValue(n), el.style.getPropertyPriority(n)]);
      mark(el);
    }, true);
  }
  send({ told: "ready" });
})();
