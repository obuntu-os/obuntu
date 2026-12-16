// Cached fleet data for the current page view. A mutation calls invalidate() so the next draw is fresh.
import { api } from "./api.js";
export function makeData() {
  let cache = new Map();
  const memo = (k, fn) => { if (!cache.has(k)) cache.set(k, fn().catch((e) => { cache.delete(k); throw e; })); return cache.get(k); };
  return {
    invalidate: () => { cache = new Map(); },
    tenant: () => memo("tenant", () => api("GET", "/v1/tenant")),
    devices: () => memo("devices", () => api("GET", "/v1/devices").then((r) => r.devices)),
    device: (id) => memo("device:" + id, () => api("GET", "/v1/devices/" + id)),
    compliance: () => memo("compliance", () => api("GET", "/v1/compliance")),
    policies: () => memo("policies", () => api("GET", "/v1/policy").then((r) => r.policies)),
    bundle: (serial) => memo("bundle:" + serial, () => api("GET", "/v1/policy/" + serial).then((r) => ({ ...r, doc: JSON.parse(r.bundle) }))),
    audit: () => memo("audit", () => api("GET", "/v1/audit").then((r) => r.events)),
    admins: () => memo("admins", () => api("GET", "/v1/admins").then((r) => r.admins ?? r, () => api("GET", "/v1/tenant").then((t) => t.admins))),
    schema: () => memo("schema", () => api("GET", "/console/api/policy/schema").then((r) => r.sections)),
  };
}
/** The settings of the newest bundle that targets everyone (or null). */
export async function currentPolicy(data) {
  const list = await data.policies();
  const p = list.find((x) => !x.targets.length || x.targets.includes("all"));
  return p ? { ...p, doc: (await data.bundle(p.serial)).doc } : null;
}
export const TOP = new Set(["schema", "org", "serial", "issued", "expires", "targets", "description"]);
export const settingsOf = (doc) => Object.fromEntries(Object.entries(doc).filter(([k]) => !TOP.has(k)));
