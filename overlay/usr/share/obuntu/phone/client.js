/* Obuntu phone companion: the protocol (pairing, signed requests, checking the computer's signature).
   No DOM here, so the same file runs in the phone's browser and in the Node interop test. */
(function (root) {
  'use strict';
  const C = root.OPhoneCrypto || require('./crypto.js');
  const te = new TextEncoder(), td = new TextDecoder();

  function create(opts) {
    const f = opts.fetch || root.fetch.bind(root);
    const st = { dev: opts.dev || null, session: null };

    async function signedFetch(method, path, obj, sess) {
      const dev = st.dev;
      const body = obj ? te.encode(JSON.stringify(obj)) : new Uint8Array(0);
      const ts = String(Math.floor(Date.now() / 1000)), n = C.nonce();
      const sig = await C.sign(dev.priv, await C.reqMessage(method, path, ts, n, body, sess || ''));
      const headers = { 'X-Device': dev.id, 'X-Ts': ts, 'X-Nonce': n, 'X-Sig': C.b64u(sig) };
      if (sess) headers.Authorization = 'Bearer ' + sess;
      if (obj) headers['Content-Type'] = 'application/json';
      const r = await f(path, { method, headers, body: obj ? body : undefined, cache: 'no-store' });
      const buf = new Uint8Array(await r.arrayBuffer());
      const ss = r.headers.get('X-Srv-Sig');
      let ok = false;
      if (ss) ok = await C.verify(C.unb64u(dev.srvPub), await C.respMessage(n, r.status, buf), C.unb64u(ss));
      let data = {};
      try { data = JSON.parse(td.decode(buf) || '{}'); } catch (e) { /* not JSON */ }
      return { status: r.status, ok, data };
    }

    async function hello() {
      const r = await signedFetch('POST', '/api/session', {}, '');
      if (r.status === 401) throw new Error('removed');
      if (!r.ok || r.status !== 200) throw new Error('unverified');
      const d = st.dev;
      if (r.data.enc_pub !== d.encPub || !(await C.verify(C.unb64u(d.srvPub), C.encMessage(C.unb64u(r.data.enc_pub)), C.unb64u(r.data.enc_sig)))) throw new Error('unverified');
      st.session = r.data.session;
    }

    async function call(method, path, obj, retry) {
      if (!st.session) await hello();
      const r = await signedFetch(method, path, obj, st.session);
      if (r.status === 401 && r.data.error === 'session' && !retry) { st.session = null; return call(method, path, obj, true); }
      if (r.status === 401) throw new Error('removed');
      if (!r.ok && r.status === 200) throw new Error('unverified');
      return r;
    }

    // The computer's identity key, checked against the QR's fingerprint `k`, and its encryption key (signed by the identity key):
    // needed BEFORE pairing so the laptop password can be encrypted for this computer only.
    async function pairKey(k) {
      const r = await f('/api/pairkey', { cache: 'no-store' });
      if (!r.ok) throw new Error('Could not reach the computer. Is the code still showing?');
      let j = {};
      try { j = JSON.parse(td.decode(new Uint8Array(await r.arrayBuffer()))); } catch (e) { /* ignore */ }
      const srv = C.unb64u(j.srv_pub || ''), enc = C.unb64u(j.enc_pub || '');
      const good = (await C.fingerprint(srv)) === k && await C.verify(srv, C.encMessage(enc), C.unb64u(j.enc_sig || ''));
      if (!good) throw new Error('This is not the computer in the QR code. Nothing was sent.');
      return { user: String(j.user || '').slice(0, 64), srv, enc };
    }

    // token and k come from the QR's fragment; k is the fingerprint of the computer's identity key.
    // Pairing needs the QR's token AND the computer user's login password (encrypted end to end, bound to this token and nonce).
    async function pair(token, k, name, password) {
      if (!password) throw new Error('Enter the password you use to log in to the computer.');
      const pk = await pairKey(k);
      const key = await C.newDeviceKey(), n = C.nonce();
      const sig = await C.sign(key.priv, C.pairMessage(token, name, n));
      const pw = C.b64u(await C.encryptPassword(pk.enc, password, 'pair|' + token + '|' + n));
      const r = await f('/api/pair', { method: 'POST', headers: { 'Content-Type': 'application/json' }, cache: 'no-store',
        body: JSON.stringify({ token, name, pub: C.b64u(key.pub), nonce: n, sig: C.b64u(sig), pw }) });
      const buf = new Uint8Array(await r.arrayBuffer());
      let j = {};
      try { j = JSON.parse(td.decode(buf)); } catch (e) { /* ignore */ }
      if (r.status === 409) throw new Error(j.error || 'Too many phones are paired.');
      if (r.status === 403 && j.error === 'password') throw new Error('That password is not right for the computer. Try again.');
      if (r.status === 429) throw new Error(j.error || 'Too many tries. Wait a few minutes and make a new code on the computer.');
      if (!r.ok) throw new Error('That code did not work. It may have expired: make a new one on the computer.');
      const srv = C.unb64u(j.srv_pub);
      const good = (await C.fingerprint(srv)) === k && r.headers.get('X-Srv-Sig')
        && await C.verify(srv, await C.respMessage(n, r.status, buf), C.unb64u(r.headers.get('X-Srv-Sig')))
        && await C.verify(srv, C.encMessage(C.unb64u(j.enc_pub)), C.unb64u(j.enc_sig));
      if (!good) throw new Error('This is not the computer in the QR code. Nothing was saved.');
      st.dev = { id: j.device, name: j.name, priv: key.priv, pub: C.b64u(key.pub), srvPub: j.srv_pub, encPub: j.enc_pub };
      st.session = null;
      return st.dev;
    }

    const sendPassword = async (card, value) =>
      call('POST', '/api/password', { id: card.id, seen: card.seen, ct: C.b64u(await C.encryptPassword(C.unb64u(st.dev.encPub), value, card.id)) });
    const answer = (card, decision, extra) => call('POST', '/api/answer', Object.assign({ id: card.id, seen: card.seen, decision }, extra || {}));

    return { st, call, pair, pairKey, hello, sendPassword, answer };
  }

  const api = { create };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.OPhoneClient = api;
})(typeof globalThis !== 'undefined' ? globalThis : this);
