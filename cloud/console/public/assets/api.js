// The only place that talks to the server. Credentials are the HttpOnly session cookie (never readable here);
// the CSRF token and chosen organisation live in memory only: nothing sensitive goes to localStorage.
export class ApiError extends Error {
  constructor(status, code, message) { super(message || code); this.status = status; this.code = code; }
}
const state = { csrf: "", tenant: "" };
export const setTenant = (t) => { state.tenant = t; };

export async function api(method, path, body) {
  const headers = { accept: "application/json" };
  if (state.csrf) headers["x-csrf-token"] = state.csrf;
  if (state.tenant) headers["x-obuntu-tenant"] = state.tenant;
  if (body !== undefined) headers["content-type"] = "application/json";
  const r = await fetch(path, { method, headers, credentials: "same-origin", cache: "no-store", body: body === undefined ? undefined : JSON.stringify(body) });
  const text = await r.text();
  let data = text;
  try { data = JSON.parse(text); } catch { /* csv or empty */ }
  if (!r.ok) throw new ApiError(r.status, data?.error || "error", data?.message || friendly(r.status, data?.error));
  return data;
}
function friendly(status, code) {
  if (status === 403 && code === "read_only") return "Your role is read-only.";
  if (status === 403) return "Your role does not allow this.";
  if (status === 429) return "Too many requests. Wait a minute and try again.";
  return code || `Error ${status}`;
}

/** Returns the session, or {login:{...}} when nobody is signed in. */
export async function boot() {
  try {
    const s = await api("GET", "/console/api/session");
    state.csrf = s.csrf;
    return s;
  } catch (e) {
    if (e instanceof ApiError && e.status === 401) {
      const r = await fetch("/console/api/session", { credentials: "same-origin" }).then((x) => x.json()).catch(() => ({}));
      return { login: r.login || {} };
    }
    throw e;
  }
}
export async function directoryLogin(username, password) {
  const r = await api("POST", "/console/auth/directory", { username, password });
  state.csrf = r.csrf;
}
export async function logout() { await api("POST", "/console/auth/logout", {}); state.csrf = ""; }
