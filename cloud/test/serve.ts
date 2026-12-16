// Local end-to-end server for the Python client tests: the real Worker code on a loopback port with
// an in-memory database and a fake identity provider. Nothing touches the network or Cloudflare.
//   node --experimental-sqlite test/serve.ts      -> prints one JSON line, then serves until stdin closes
import { createServer } from "node:http";
import { makeWorld, newCode, newTenant } from "./helpers.ts";

const w = await makeWorld();
const t = await newTenant(w, "Example Ltd", "admin1");
const code = await newCode(w, t.tok);
const code2 = await newCode(w, t.tok);
const srv = createServer(async (req, res) => {
  const chunks: Buffer[] = [];
  for await (const c of req) chunks.push(c as Buffer);
  const body = chunks.length ? Buffer.concat(chunks) : undefined;
  const r = await w.call(new Request(`http://127.0.0.1:${(srv.address() as { port: number }).port}${req.url}`,
    { method: req.method, headers: req.headers as Record<string, string>, body: ["GET", "HEAD"].includes(req.method!) ? undefined : body }));
  res.writeHead(r.status, Object.fromEntries(r.headers));
  res.end(Buffer.from(await r.arrayBuffer()));
});
srv.listen(0, "127.0.0.1", () => {
  const port = (srv.address() as { port: number }).port;
  // admin token valid for the whole test run
  w.idp.token({ sub: "admin1", email: "admin1@example.com", email_verified: true }, { exp: Math.floor(Date.now() / 1000) + 3600 }).then((tok) => {
    console.log(JSON.stringify({ url: `http://127.0.0.1:${port}`, code, code2, admin_token: tok, tenant_id: t.id, tenant_pub: t.pub }));
  });
});
process.stdin.resume();
process.stdin.on("end", () => { srv.close(); process.exit(0); });
