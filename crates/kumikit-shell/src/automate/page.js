// Page automation for plugins granted `automate` (ADR 0051). The shell runs this
// function in a plugin's child webview as `(<this>)(op, args)`, in an isolated script
// world where the platform has one (WebKitGTK, WKWebView) and in the page's own world on
// WebView2. It answers with a JSON string: {"ok": value} or {"error": code, "message"}.
// The shell checks and limits what comes back; nothing here is trusted by it.
(function (op, args) {
  'use strict';
  var TEXT = 32768, ELEMENTS = 200, NAME = 120, PICK_TEXT = 2048, MARKUP = 4096;
  var STATE = '__kumikitAutomation';

  function cut(s, n) {
    s = String(s == null ? '' : s).replace(/\s+/g, ' ').trim();
    return s.length > n ? s.slice(0, n) : s;
  }
  function esc(s) {
    return window.CSS && CSS.escape ? CSS.escape(s) : String(s).replace(/[^a-zA-Z0-9_-]/g, '\\$&');
  }
  function unique(sel) {
    try { return document.querySelectorAll(sel).length === 1; } catch (e) { return false; }
  }
  // A selector that matches only `el`: its id, or a path of tag:nth-of-type steps up to
  // an ancestor with a unique id (or the root).
  function selectorOf(el) {
    if (el.id && unique('#' + esc(el.id))) return '#' + esc(el.id);
    var steps = [];
    for (var n = el; n && n.nodeType === 1; n = n.parentElement) {
      if (n !== el && n.id && unique('#' + esc(n.id))) { steps.unshift('#' + esc(n.id)); break; }
      var tag = n.localName, i = 1;
      for (var s = n.previousElementSibling; s; s = s.previousElementSibling) if (s.localName === tag) i++;
      steps.unshift(n.parentElement ? tag + ':nth-of-type(' + i + ')' : tag);
    }
    return steps.join(' > ');
  }
  function visible(el) {
    if (!el.getClientRects().length) return false;
    var st = getComputedStyle(el);
    return st.visibility !== 'hidden' && st.display !== 'none';
  }
  function role(el) {
    var r = el.getAttribute('role');
    if (r) return r;
    var t = el.localName;
    if (t === 'a') return el.hasAttribute('href') ? 'link' : 'generic';
    if (t === 'button' || t === 'summary') return 'button';
    if (t === 'select') return 'combobox';
    if (t === 'textarea') return 'textbox';
    if (t === 'input') {
      var type = (el.getAttribute('type') || 'text').toLowerCase();
      if (type === 'checkbox' || type === 'radio') return type;
      if (type === 'range') return 'slider';
      if (type === 'button' || type === 'submit' || type === 'reset' || type === 'image') return 'button';
      return type === 'search' ? 'searchbox' : 'textbox';
    }
    if (el.isContentEditable) return 'textbox';
    return 'generic';
  }
  function name(el) {
    var by = el.getAttribute('aria-labelledby');
    if (by) {
      var parts = by.split(/\s+/).map(function (id) { var x = document.getElementById(id); return x ? x.textContent : ''; });
      if (parts.join('').trim()) return cut(parts.join(' '), NAME);
    }
    var direct = el.getAttribute('aria-label') || el.getAttribute('alt') || el.getAttribute('title');
    if (direct) return cut(direct, NAME);
    if (el.labels && el.labels.length) return cut(el.labels[0].textContent, NAME);
    var ph = el.getAttribute('placeholder');
    if (ph) return cut(ph, NAME);
    var type = (el.getAttribute('type') || '').toLowerCase();
    if (el.localName === 'input' && (type === 'submit' || type === 'button' || type === 'reset')) return cut(el.getAttribute('value'), NAME);
    return cut(el.innerText || el.textContent, NAME);
  }
  function bounds(el) {
    var r = el.getBoundingClientRect();
    return { x: r.left, y: r.top, width: r.width, height: r.height };
  }
  function find(selector) {
    var el;
    try { el = document.querySelector(selector); } catch (e) { throw { code: 'invalid', message: 'not a CSS selector: ' + selector }; }
    if (!el) throw { code: 'not_found', message: 'no element matches ' + selector };
    return el;
  }
  // The element's markup without scripts, event handlers or form values.
  function markup(el) {
    var c = el.cloneNode(true);
    var all = [c].concat(Array.prototype.slice.call(c.querySelectorAll('*')));
    all.forEach(function (n) {
      if (n.localName === 'script' || n.localName === 'style') { n.remove(); return; }
      Array.prototype.slice.call(n.attributes).forEach(function (a) {
        if (/^on/i.test(a.name) || a.name === 'value' || /^javascript:/i.test(a.value)) n.removeAttribute(a.name);
      });
      if (n.localName === 'textarea') n.textContent = '';
    });
    var html = c.outerHTML;
    return html.length > MARKUP ? html.slice(0, MARKUP) : html;
  }
  function described(el) {
    return {
      url: location.href, title: document.title, selector: selectorOf(el), tag: el.localName,
      text: cut(el.innerText || el.textContent, PICK_TEXT), markup: markup(el), bounds: bounds(el)
    };
  }

  var INTERACTIVE = 'a[href],button,input:not([type=hidden]),select,textarea,summary,[contenteditable=""],' +
    '[contenteditable=true],[role=button],[role=link],[role=checkbox],[role=radio],[role=tab],[role=menuitem],' +
    '[role=option],[role=switch],[role=textbox],[role=combobox],[onclick],[tabindex]:not([tabindex="-1"])';

  function inspect() {
    var elements = [];
    var nodes = document.querySelectorAll(INTERACTIVE);
    for (var i = 0; i < nodes.length && elements.length < ELEMENTS; i++) {
      var el = nodes[i];
      if (!visible(el)) continue;
      elements.push({ selector: selectorOf(el), role: role(el), name: name(el), tag: el.localName });
    }
    var text = document.body ? document.body.innerText || '' : '';
    return { url: location.href, title: document.title, text: text.length > TEXT ? text.slice(0, TEXT) : text, elements: elements };
  }

  function click(selector) {
    var el = find(selector);
    el.scrollIntoView({ block: 'center', inline: 'center' });
    var r = el.getBoundingClientRect();
    var at = { bubbles: true, cancelable: true, composed: true, view: window, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2, button: 0 };
    var P = window.PointerEvent || MouseEvent;
    el.dispatchEvent(new P('pointerdown', at));
    el.dispatchEvent(new MouseEvent('mousedown', at));
    if (typeof el.focus === 'function') el.focus();
    el.dispatchEvent(new P('pointerup', at));
    el.dispatchEvent(new MouseEvent('mouseup', at));
    el.click();
    return null;
  }

  function type(selector, text) {
    var el = find(selector);
    el.scrollIntoView({ block: 'center', inline: 'center' });
    if (typeof el.focus === 'function') el.focus();
    var proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype
      : el instanceof HTMLSelectElement ? HTMLSelectElement.prototype
      : el instanceof HTMLInputElement ? HTMLInputElement.prototype : null;
    if (proto) {
      // The native setter, so frameworks that track `value` see the change.
      Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, text);
    } else if (el.isContentEditable) {
      var range = document.createRange();
      range.selectNodeContents(el);
      var sel = getSelection();
      sel.removeAllRanges();
      sel.addRange(range);
      if (!document.execCommand('insertText', false, text)) el.textContent = text;
    } else {
      throw { code: 'invalid', message: selector + ' is not a text field' };
    }
    el.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
    return null;
  }

  // Picking: hover highlights, a click picks, Escape cancels. The shell polls `poll`
  // while a pick is on; `pick_cancel` or a new page ends it.
  function stopPick(s) {
    window.removeEventListener('mousemove', s.move, true);
    window.removeEventListener('click', s.click, true);
    window.removeEventListener('mousedown', s.swallow, true);
    window.removeEventListener('mouseup', s.swallow, true);
    window.removeEventListener('keydown', s.key, true);
    if (s.box.parentNode) s.box.parentNode.removeChild(s.box);
  }
  function pick() {
    if (window[STATE]) stopPick(window[STATE]);
    var box = document.createElement('div');
    box.style.cssText = 'position:fixed;z-index:2147483647;pointer-events:none;outline:2px solid #3b82f6;' +
      'background:rgba(59,130,246,.15);border-radius:2px;display:none';
    var s = { state: 'picking', element: null, box: box };
    s.move = function (e) {
      var t = e.target;
      if (!t || t.nodeType !== 1) return;
      var r = t.getBoundingClientRect();
      box.style.display = 'block';
      box.style.left = r.left + 'px'; box.style.top = r.top + 'px';
      box.style.width = r.width + 'px'; box.style.height = r.height + 'px';
    };
    s.swallow = function (e) { e.preventDefault(); e.stopImmediatePropagation(); };
    s.click = function (e) {
      s.swallow(e);
      if (e.target && e.target.nodeType === 1) { s.element = described(e.target); s.state = 'picked'; }
      stopPick(s);
    };
    s.key = function (e) {
      if (e.key === 'Escape') { s.swallow(e); s.state = 'ended'; stopPick(s); }
    };
    window.addEventListener('mousemove', s.move, true);
    window.addEventListener('click', s.click, true);
    window.addEventListener('mousedown', s.swallow, true);
    window.addEventListener('mouseup', s.swallow, true);
    window.addEventListener('keydown', s.key, true);
    (document.body || document.documentElement).appendChild(box);
    window[STATE] = s;
    return null;
  }
  function poll() {
    var s = window[STATE];
    // A new page has no pick: it ended.
    if (!s) return { state: 'ended' };
    if (s.state !== 'picking') delete window[STATE];
    return s.state === 'picked' ? { state: 'picked', element: s.element } : { state: s.state };
  }
  function pickCancel() {
    var s = window[STATE];
    if (s) { stopPick(s); delete window[STATE]; }
    return null;
  }

  try {
    var value;
    switch (op) {
      case 'inspect': value = inspect(); break;
      case 'click': value = click(args.selector); break;
      case 'type': value = type(args.selector, args.text); break;
      case 'pick': value = pick(); break;
      case 'poll': value = poll(); break;
      case 'pick_cancel': value = pickCancel(); break;
      default: throw { code: 'invalid', message: 'unknown operation ' + op };
    }
    return JSON.stringify({ ok: value });
  } catch (e) {
    if (e && typeof e.code === 'string') return JSON.stringify({ error: e.code, message: String(e.message) });
    return JSON.stringify({ error: 'page', message: String(e && e.message || e) });
  }
})
