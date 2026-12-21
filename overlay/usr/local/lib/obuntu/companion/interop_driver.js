// Test helper for companion_tests.py: the phone web app's real protocol code (client.js + crypto.js) in Node,
// talking to a real server. Usage: node interop_driver.js WEBDIR BASEURL QRURL MODE   (MODE: approve | deny | access | password:VALUE)
const path = require('node:path');
const web = process.argv[2], base = process.argv[3], qr = new URL(process.argv[4]), mode = process.argv[5];
const { create } = require(path.join(web, 'client.js'));
(async () => {
  const h = new URLSearchParams(qr.hash.slice(1));
  const cl = create({ fetch: (p, init) => fetch(base + p, init) });
  await cl.pair(h.get('t'), h.get('k'), 'Test phone', process.env.OBUNTU_STANDIN_LOGIN_PASSWORD || 'stand-in-login-password');
  const cards = await cl.call('GET', '/api/cards');
  const card = cards.data.card;
  let r;
  if (!card) r = { status: 0 };
  else if (mode.startsWith('password:')) r = await cl.sendPassword(card, mode.slice(9));
  else if (mode === 'access') r = await cl.answer(card, 'approve', { scopes: card.scopes.map((s) => s.id), remember: 'once' });
  else r = await cl.answer(card, mode);
  const notes = await cl.call('GET', '/api/notifications');
  console.log(JSON.stringify({ card: card ? { kind: card.kind, summary: card.summary } : null, status: r.status, data: r.data, notes: notes.data.items.length }));
})().catch((e) => { console.log(JSON.stringify({ error: String(e.message || e) })); process.exit(1); });
