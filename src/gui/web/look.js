// Runs in a world of its own beside the page, which can neither see nor change any of this.
(() => {
  if (globalThis.kinwire) return;
  const known = new Map(), names = new WeakMap();
  let next = 1;
  const ACTS = 'a[href],button,input,select,textarea,summary,[contenteditable=""],[contenteditable="true"],[onclick],' +
    ['button', 'link', 'checkbox', 'radio', 'switch', 'tab', 'menuitem', 'option', 'combobox', 'textbox', 'slider'].map(r => `[role="${r}"]`).join(',');
  const BLOCK = /^(block|flex|grid|list-item|table|table-row|flow-root)$/;
  const SKIP = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'HEAD', 'META', 'LINK']);
  const short = (text, most = 160) => {
    text = (text || '').replace(/\s+/g, ' ').trim();
    return text.length > most ? text.slice(0, most) + '…' : text;
  };
  const style = e => e.ownerDocument.defaultView.getComputedStyle(e);
  const shown = e => {
    const s = style(e);
    if (s.display === 'contents') return true;
    if (s.display === 'none' || s.visibility === 'hidden' || s.opacity === '0') return false;
    return e.getClientRects().length > 0;
  };
  const secret = e => e.tagName === 'INPUT' && e.type === 'password';
  const name = e => {
    const by = (e.getAttribute('aria-labelledby') || '').split(/\s+/).filter(Boolean)
      .map(id => e.ownerDocument.getElementById(id)?.textContent).join(' ');
    const label = e.labels && e.labels.length ? [...e.labels].map(l => l.textContent).join(' ') : '';
    const inner = ['INPUT', 'SELECT', 'TEXTAREA'].includes(e.tagName) ? '' : e.innerText;
    const button = e.tagName === 'INPUT' && /^(submit|button|reset)$/.test(e.type) ? e.value : '';
    const picture = e.querySelector?.('img[alt],svg title');
    return short(e.getAttribute('aria-label') || by || label || button || inner || e.getAttribute('placeholder') ||
      e.getAttribute('title') || picture?.getAttribute('alt') || picture?.textContent || e.getAttribute('name'));
  };
  const role = e => {
    const own = e.getAttribute('role');
    if (own) return own;
    switch (e.tagName) {
      case 'A': return 'link';
      case 'SELECT': return 'choice';
      case 'TEXTAREA': return 'field';
      case 'INPUT': return /^(submit|button|reset|image)$/.test(e.type) ? 'button' : /^(checkbox|radio|file)$/.test(e.type) ? e.type : 'field';
      default: return e.isContentEditable ? 'field' : 'button';
    }
  };
  const number = e => {
    let n = names.get(e);
    if (!n) { n = next++; names.set(e, n); known.set(n, new WeakRef(e)); }
    return n;
  };
  const about = e => {
    const more = [];
    if (secret(e)) more.push(e.value ? 'password, filled in' : 'password');
    else if (e.tagName === 'SELECT') more.push(`is "${short(e.selectedOptions[0]?.text)}"`, 'of ' + [...e.options].slice(0, 20).map(o => `"${short(o.text, 40)}"`).join(', '));
    else if (role(e) === 'field' && (e.value || '')) more.push(`is "${short(e.value)}"`);
    if (e.checked || e.getAttribute('aria-checked') === 'true') more.push('ticked');
    if (e.getAttribute('aria-expanded')) more.push(e.getAttribute('aria-expanded') === 'true' ? 'open' : 'closed');
    if (e.disabled || e.getAttribute('aria-disabled') === 'true') more.push('disabled');
    if (e.tagName === 'A') {
      const to = e.href.startsWith(location.origin + '/') ? e.href.slice(location.origin.length) : e.href;
      more.push('to ' + short(to, 100));
    }
    return more.length ? ' (' + more.join(', ') + ')' : '';
  };
  const get = n => known.get(n)?.deref();
  const find = n => {
    const e = get(n);
    if (!e || !e.isConnected) throw new Error(`There is no [${n}] on the page any more. Read it again`);
    return e;
  };
  // Where something is in the window, also inside of frames.
  const place = e => {
    const r = e.getBoundingClientRect();
    let [x, y] = [r.left + r.width / 2, r.top + r.height / 2];
    for (let w = e.ownerDocument.defaultView; w !== window && w.frameElement; w = w.parent) {
      const f = w.frameElement.getBoundingClientRect();
      x += f.left + w.frameElement.clientLeft; y += f.top + w.frameElement.clientTop;
    }
    return { x, y };
  };
  const active = () => {
    let e = document.activeElement;
    while (e && (e.shadowRoot?.activeElement || e.contentDocument?.activeElement)) e = e.shadowRoot?.activeElement || e.contentDocument.activeElement;
    return e;
  };
  globalThis.kinwire = {
    // Numbers go on from page to page, so that an old one never means something new.
    begin(n) { next = Math.max(next, n); },
    next: () => next,
    read(from, most) {
      const out = [];
      let line = '', size = 0, cut = false;
      const end = (before = '') => {
        const text = line.replace(/\s+/g, ' ').trim();
        line = '';
        if (!text || cut) return;
        if (size + text.length > most) { cut = true; return; }
        size += text.length + 1; out.push(before + text);
      };
      const walk = e => {
        if (cut) return;
        if (e.nodeType === 3) { line += e.data; return; }
        if (e.nodeType !== 1 || SKIP.has(e.tagName) || e.getAttribute('aria-hidden') === 'true' || !shown(e)) return;
        if (e.matches(ACTS) || (style(e).cursor === 'pointer' && style(e.parentElement || e).cursor !== 'pointer')) {
          const big = e.querySelector?.(ACTS);
          if (!big || e.matches('a[href],button')) { line += ` [${number(e)}] ${role(e)} "${name(e)}"${about(e)} `; return; }
        }
        if (e.tagName === 'IFRAME' || e.tagName === 'FRAME') {
          const inside = e.contentDocument?.body;
          end();
          if (inside) { line = 'Frame:'; end(); walk(inside); end(); } else { line = `(a frame of another site, ${short(e.src, 80)}, which cannot be read here)`; end(); }
          return;
        }
        if (e.tagName === 'IMG') { if (e.alt) line += ` (picture: ${short(e.alt)}) `; return; }
        if (e.tagName === 'BR') { end(); return; }
        if (e.tagName === 'CANVAS' || e.tagName === 'VIDEO') { line += ` (${e.tagName.toLowerCase()}, only to be seen in a picture) `; return; }
        const head = /^H([1-6])$/.exec(e.tagName), block = head || BLOCK.test(style(e).display);
        if (block) end();
        for (const child of (e.shadowRoot || e).childNodes) {
          if (child.tagName === 'SLOT' || e.tagName === 'SLOT') (child.assignedNodes?.() || [child]).forEach(walk); else walk(child);
        }
        if (block) end(head ? '#'.repeat(+head[1]) + ' ' : e.tagName === 'LI' ? '- ' : '');
        else if (/^T[DH]$/.test(e.tagName)) line += ' | ';
      };
      walk(from ? find(from) : document.body || document.documentElement);
      end();
      const d = document.scrollingElement || document.documentElement;
      const below = Math.max(0, Math.round(d.scrollHeight - innerHeight - d.scrollTop));
      return { text: out.join('\n'), cut, below };
    },
    at(n) {
      const e = find(n);
      e.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
      if (!shown(e)) throw new Error(`[${n}] cannot be seen right now`);
      const at = place(e), top = e.ownerDocument === document ? document.elementFromPoint(at.x, at.y) : null;
      const near = top && (e.contains(top) || top.contains(e) || [...(e.labels || [])].some(l => l.contains(top)) || top.shadowRoot);
      if (top && !near) throw new Error(`Something lies over [${n}]: ${top.tagName.toLowerCase()} "${name(top)}". Close that first`);
      return { ...at, name: name(e) };
    },
    // Makes ready to write into something, with what is in it marked so that it is replaced.
    into(n) {
      const e = n ? find(n) : active();
      if (!e || e === document.body) throw new Error('No field is chosen. Say which one');
      if (e.disabled || e.readOnly) throw new Error('That field cannot be changed');
      e.scrollIntoView({ block: 'center', behavior: 'instant' });
      e.focus();
      if (n) { if (e.select) e.select(); else if (e.isContentEditable) e.ownerDocument.getSelection().selectAllChildren(e); }
      const kind = e.tagName === 'SELECT' ? 'choice' : secret(e) ? 'secret' : e.select || e.isContentEditable ? 'field' : 'other';
      return { kind, name: name(e), ...place(e) };
    },
    choose(n, text) {
      const e = find(n), same = o => o.text.trim() === text.trim() || o.value === text;
      const one = [...e.options].find(same) || [...e.options].find(o => o.text.toLowerCase().includes(text.trim().toLowerCase()));
      if (!one) throw new Error(`There is no "${short(text)}" in it. There are: ${[...e.options].slice(0, 30).map(o => short(o.text, 40)).join(', ')}`);
      e.value = one.value;
      e.dispatchEvent(new Event('input', { bubbles: true })); e.dispatchEvent(new Event('change', { bubbles: true }));
      return one.text.trim();
    },
    // Whether what has the keyboard is for a password.
    // In a frame of another site, nobody can tell, so that counts as one.
    secret() { const e = active(); return !!e && (secret(e) || (/^I?FRAME$/.test(e.tagName) && !e.contentDocument)); },
    marked() {
      const e = active();
      if (e && !secret(e) && typeof e.selectionStart === 'number') return e.value.slice(e.selectionStart, e.selectionEnd);
      return (e?.ownerDocument || document).getSelection()?.toString() || '';
    },
    has: text => (document.body?.innerText || '').toLowerCase().includes(text.toLowerCase()),
  };
})()
