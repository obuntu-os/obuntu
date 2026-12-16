// Cloudflare Worker entry with the web console: API (src/index.ts) + browser sign-in/sessions (src/web.ts).
// Static files (console/public) are served by Workers Static Assets (wrangler.toml [assets]).
import { handleWeb, type WebEnv } from "./web.ts";
import { renewExpiring } from "./policy.ts";
import { fetchJsonCached } from "./web.ts";

export default {
  fetch: (req: Request, env: WebEnv) => handleWeb(req, env),
  scheduled: async (_e: unknown, env: WebEnv) => {
    await renewExpiring({ env, now: Date.now(), fetchJwks: (u) => fetchJsonCached(u, (a, i) => fetch(a, i)) });
  },
};
