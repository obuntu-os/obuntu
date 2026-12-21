/* Obuntu phone companion web app. Vanilla JS, no inline code (strict CSP), text only via textContent. */
(function () {
  'use strict';
  const C = OPhoneCrypto;
  const $ = (id) => document.getElementById(id);
  const te = new TextEncoder(), td = new TextDecoder();
  let dev = null, polling = false, shownCard = '', cardAt = 0;

  // ---- the phone's own state: its non-extractable key and the pinned identity of the computer (IndexedDB)
  const db = () => new Promise((res, rej) => { const r = indexedDB.open('obuntu-phone', 1); r.onupgradeneeded = () => r.result.createObjectStore('kv'); r.onsuccess = () => res(r.result); r.onerror = () => rej(r.error); });
  const kv = async (mode, fn) => { const d = await db(); return new Promise((res, rej) => { const t = d.transaction('kv', mode), q = fn(t.objectStore('kv')); t.oncomplete = () => res(q && q.result); t.onerror = () => rej(t.error); }); };
  const load = () => kv('readonly', (s) => s.get('device'));
  const save = (v) => kv('readwrite', (s) => s.put(v, 'device'));
  const forget = () => kv('readwrite', (s) => s.delete('device'));

  function show(which) { for (const id of ['pair', 'home', 'lost']) $(id).hidden = id !== which; }
  function conn(text, cls) { const c = $('conn'); c.textContent = text; c.className = 'conn ' + (cls || ''); }

  // ---- the protocol (client.js): signed requests; every answer must carry the computer's signature
  const client = OPhoneClient.create({ dev: null });
  const call = (m, p, o) => client.call(m, p, o);
  const doPair = async (token, k, name, pw) => { dev = await client.pair(token, k, name, pw); await save(dev); };

  // ---- cards
  function el(tag, text, cls) { const e = document.createElement(tag); if (text !== undefined) e.textContent = text; if (cls) e.className = cls; return e; }
  function btn(text, cls, fn) { const b = el('button', text, cls); b.type = 'button'; b.addEventListener('click', fn); return b; }

  function renderCard(c) {
    const box = $('cardBox');
    if (!c) { box.replaceChildren(); shownCard = ''; return; }
    if (c.id === shownCard) return;             // do not redraw under the person's finger
    shownCard = c.id; cardAt = Date.now();
    const card = el('div', undefined, 'card');
    const msg = el('p', undefined, 'err'); msg.setAttribute('role', 'alert');
    const send = async (extra) => {
      const buttons = card.querySelectorAll('button'); buttons.forEach((b) => { b.disabled = true; });
      try { const r = await extra(); if (r.status !== 200) { msg.textContent = r.data.error || 'That did not work.'; if (r.status !== 409) buttons.forEach((b) => { b.disabled = false; }); else shownCard = ''; } else { card.replaceChildren(el('p', 'Sent.', 'muted')); } }
      catch (e) { msg.textContent = 'Could not reach the computer.'; buttons.forEach((b) => { b.disabled = false; }); }
      poll(true);
    };
    const answer = (decision, extra) => () => send(() => call('POST', '/api/answer', Object.assign({ id: c.id, seen: c.seen, decision }, extra && extra())));
    const os = c.kind === 'system-auth' || c.kind === 'usb-auth' || c.kind === 'os-permission';
    if (os) {
      // an operating-system prompt (polkit, sudo, USB device, other permission): shown prominently, with who asked and what for
      card.className = 'card os';
      const head = el('div', undefined, 'oshead'); const sh = el('span', c.kind === 'usb-auth' ? '\u{1F50C}' : '\u{1F6E1}', 'shield'); sh.setAttribute('aria-hidden', 'true');
      head.append(sh, el('h1', c.kind === 'system-auth' ? 'Administrator password needed' : (c.kind === 'usb-auth' ? 'New USB device' : 'Permission needed')));
      card.append(head, el('p', c.summary, 'ossummary'));
      const facts = el('dl', undefined, 'facts');
      const fact = (k, v) => { if (v) { facts.append(el('dt', k), el('dd', v)); } };
      fact('Asked by', c.program); fact('Account', c.account); fact('Action', c.action_id);
      for (const d of c.details || []) fact(d.label, d.value);
      card.append(facts);
      if (c.warn) card.append(el('p', c.warn, 'err'));
      if (c.notice) card.append(el('p', c.notice, 'err'));
      const orow = el('div', undefined, 'row');
      let oprimary;
      if (c.kind === 'system-auth') {
        card.append(el('label', 'Password for ' + (c.account || 'your account')));
        const pw = el('input'); pw.type = 'password'; pw.autocomplete = 'off'; pw.setAttribute('autocapitalize', 'off'); pw.setAttribute('spellcheck', 'false');
        card.append(pw);
        oprimary = btn('Authenticate', 'primary', () => {
          const v = pw.value; if (!v) return;
          pw.value = '';
          send(async () => call('POST', '/api/password', { id: c.id, seen: c.seen, ct: C.b64u(await C.encryptPassword(C.unb64u(dev.encPub), v, c.id)) }));
        });
        orow.append(oprimary, btn('Cancel', '', answer('deny')));
        card.append(el('p', 'Encrypted on this phone for your computer only. Never stored here. The screen of the computer is not unlocked by this.', 'reason'));
      } else {
        oprimary = btn(c.allow_label || 'Allow', 'primary', answer('approve'));
        orow.append(oprimary, btn(c.deny_label || 'Deny', 'danger', answer('deny')));
      }
      oprimary.disabled = true; setTimeout(() => { if (oprimary.isConnected) oprimary.disabled = false; }, 900);
      card.append(orow, msg);
      box.replaceChildren(card);
      if (navigator.vibrate) navigator.vibrate([60, 40, 60]);
      return;
    }
    card.append(el('h1', c.kind === 'secret' ? 'Password needed' : (c.kind === 'access' ? c.client + ' wants access' : 'Please confirm')));
    card.append(el('p', c.kind === 'secret' ? (c.summary || 'A password is needed') : c.summary));
    if (c.reason) card.append(el('p', c.reason, 'reason'));
    if (c.agent_reason) card.append(el('p', c.agent_reason, 'reason'));
    const row = el('div', undefined, 'row');
    let primary;
    if (c.kind === 'secret') {
      card.append(el('label', 'Password for ' + (c.label || 'this')));
      const pw = el('input'); pw.type = 'password'; pw.autocomplete = 'off'; pw.setAttribute('autocapitalize', 'off'); pw.setAttribute('spellcheck', 'false');
      card.append(pw);
      primary = btn('Send privately', 'primary', () => {
        const v = pw.value; if (!v) return;
        pw.value = '';
        send(async () => call('POST', '/api/password', { id: c.id, seen: c.seen, ct: C.b64u(await C.encryptPassword(C.unb64u(dev.encPub), v, c.id)) }));
      });
      card.append(el('p', 'It is encrypted on this phone for your computer only. It is never stored here.', 'reason'));
    } else if (c.kind === 'access') {
      const ticks = [];
      for (const s of c.scopes || []) {
        const lab = el('label', undefined, 'scope'); const cb = el('input'); cb.type = 'checkbox'; cb.checked = !!s.checked; ticks.push([s.id, cb]);
        const t = el('span', s.label); t.append(el('small', s.detail)); lab.append(cb, t); card.append(lab);
      }
      let always = false;
      if (c.can_remember) { const lab = el('label', undefined, 'scope'); const cb = el('input'); cb.type = 'checkbox'; cb.addEventListener('change', () => { always = cb.checked; }); lab.append(cb, el('span', 'Always allow this app')); card.append(lab); }
      else if (c.remember_note) card.append(el('p', c.remember_note, 'reason'));
      primary = btn('Allow', 'primary', answer('approve', () => ({ scopes: ticks.filter((x) => x[1].checked).map((x) => x[0]), remember: always ? 'always' : 'once' })));
    } else {
      primary = btn('Approve', 'primary', answer('approve'));
    }
    primary.disabled = true; setTimeout(() => { if (primary.isConnected) primary.disabled = false; }, 900);   // a swapped card is never answered by a stray tap
    row.append(primary, btn('Deny', '', answer('deny')), btn('Stop', 'danger', answer('abort')));
    card.append(row, msg);
    box.replaceChildren(card);
    if (navigator.vibrate) navigator.vibrate(60);
  }

  function renderNotes(items) {
    const ul = $('notes'); ul.replaceChildren();
    for (const n of items) {
      const li = el('li'); li.append(el('b', n.title || n.app), el('span', n.body)); if (n.app && n.title) li.append(el('small', n.app));
      ul.append(li);
    }
    $('noNotes').hidden = items.length > 0;
  }

  let noteTick = 0;
  async function poll(now) {
    if (polling || !dev) return;
    polling = true;
    try {
      const c = await call('GET', '/api/cards');
      renderCard(c.data.card);
      if (now || ++noteTick % 4 === 1) renderNotes((await call('GET', '/api/notifications')).data.items || []);
      conn('connected', 'ok');
    } catch (e) {
      if (e.message === 'removed') { await forget(); dev = null; client.st.dev = null; client.st.session = null; show('lost'); conn('unpaired', 'bad'); polling = false; return; }
      conn(e.message === 'unverified' ? 'cannot verify computer' : 'offline', 'bad');
    }
    polling = false;
  }

  async function start() {
    if ('serviceWorker' in navigator) navigator.serviceWorker.register('/sw.js').catch(() => {});
    dev = await load().catch(() => null);
    client.st.dev = dev; client.st.session = null;
    const h = new URLSearchParams(location.hash.slice(1));
    if (!dev && h.get('t') && h.get('k')) {
      const token = h.get('t'), k = h.get('k');
      history.replaceState(null, '', location.pathname);
      show('pair'); conn('not paired');
      client.pairKey(k).then((p) => { $('pairUser').textContent = p.user || 'your account'; }).catch((e) => { $('pairErr').textContent = e.message; $('pairBtn').disabled = true; });
      $('pairBtn').addEventListener('click', async () => {
        $('pairBtn').disabled = true; $('pairErr').textContent = '';
        const pw = $('loginPw').value; $('loginPw').value = '';
        try { await doPair(token, k, $('devName').value.trim() || 'Phone', pw); await start(); }
        catch (e) { $('pairErr').textContent = e.message; $('pairBtn').disabled = false; }
      });
      return;
    }
    if (!dev) { show('lost'); conn('not paired'); return; }
    show('home'); $('whoami').textContent = 'Paired as "' + dev.name + '".';
    $('unpairBtn').onclick = async () => { try { await call('POST', '/api/unpair', {}); } catch (e) { /* ignore */ } await forget(); dev = null; client.st.dev = null; client.st.session = null; show('lost'); conn('unpaired', 'bad'); };
    poll(true);
    setInterval(() => { if (!document.hidden) poll(false); }, 2000);
    document.addEventListener('visibilitychange', () => { if (!document.hidden) poll(true); });
  }
  start();
})();
