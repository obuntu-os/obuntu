/* Obuntu phone companion: the phone's crypto (WebCrypto). Mirrors companion/core.py byte for byte.
   Device key: ECDSA P-256, non-extractable, signs every request. The computer's identity key (pinned at pairing)
   signs every answer. A password is encrypted here (ECDH P-256 + HKDF + AES-GCM) so only the computer can open it. */
(function (root) {
  'use strict';
  const te = new TextEncoder();
  const subtle = (root.crypto || require('node:crypto').webcrypto).subtle;
  const rnd = (n) => (root.crypto || require('node:crypto').webcrypto).getRandomValues(new Uint8Array(n));

  function b64u(buf) {
    const u = new Uint8Array(buf);
    let s = '';
    for (let i = 0; i < u.length; i++) s += String.fromCharCode(u[i]);
    return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  }
  function unb64u(s) {
    s = String(s).replace(/-/g, '+').replace(/_/g, '/');
    while (s.length % 4) s += '=';
    const bin = atob(s), u = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i);
    return u;
  }
  const hex = (buf) => Array.from(new Uint8Array(buf), (b) => b.toString(16).padStart(2, '0')).join('');
  const sha256 = (bytes) => subtle.digest('SHA-256', bytes);
  const cat = (...parts) => { const n = parts.reduce((a, p) => a + p.length, 0), o = new Uint8Array(n); let i = 0; for (const p of parts) { o.set(p, i); i += p.length; } return o; };

  async function newDeviceKey() {
    const kp = await subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify']);
    return { priv: kp.privateKey, pub: new Uint8Array(await subtle.exportKey('raw', kp.publicKey)) };
  }
  const sign = async (priv, bytes) => new Uint8Array(await subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, priv, bytes));
  async function verify(pubRaw, bytes, sig) {
    const k = await subtle.importKey('raw', pubRaw, { name: 'ECDSA', namedCurve: 'P-256' }, false, ['verify']);
    return subtle.verify({ name: 'ECDSA', hash: 'SHA-256' }, k, sig, bytes);
  }
  async function fingerprint(pubRaw) { return b64u((await sha256(pubRaw)).slice(0, 16)); }
  const nonce = () => b64u(rnd(16));

  async function reqMessage(method, path, ts, nonce_, body, session) {
    return te.encode(['req', method, path, ts, nonce_, hex(await sha256(body)), session].join('\n'));
  }
  async function respMessage(nonce_, status, body) {
    return te.encode(['resp', nonce_, String(status), hex(await sha256(body))].join('\n'));
  }
  const pairMessage = (token, name, nonce_) => te.encode(['pair', token, name, nonce_].join('\n'));
  const encMessage = (encPub) => cat(te.encode('enc\n'), encPub);

  async function encryptPassword(encPubRaw, value, cardId) {
    const eph = await subtle.generateKey({ name: 'ECDH', namedCurve: 'P-256' }, true, ['deriveBits']);
    const srv = await subtle.importKey('raw', encPubRaw, { name: 'ECDH', namedCurve: 'P-256' }, false, []);
    const shared = await subtle.deriveBits({ name: 'ECDH', public: srv }, eph.privateKey, 256);
    const hk = await subtle.importKey('raw', shared, 'HKDF', false, ['deriveKey']);
    const key = await subtle.deriveKey({ name: 'HKDF', hash: 'SHA-256', salt: new Uint8Array(0), info: te.encode('obuntu-phone/pw/v1|' + cardId) },
      hk, { name: 'AES-GCM', length: 256 }, false, ['encrypt']);
    const iv = rnd(12);
    const ct = new Uint8Array(await subtle.encrypt({ name: 'AES-GCM', iv, additionalData: te.encode(cardId) }, key, te.encode(value)));
    return cat(new Uint8Array(await subtle.exportKey('raw', eph.publicKey)), iv, ct);
  }

  const api = { b64u, unb64u, hex, sha256, cat, newDeviceKey, sign, verify, fingerprint, nonce, reqMessage, respMessage, pairMessage, encMessage, encryptPassword };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.OPhoneCrypto = api;
})(typeof globalThis !== 'undefined' ? globalThis : this);
