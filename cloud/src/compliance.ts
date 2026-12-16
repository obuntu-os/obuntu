// Compliance / evidence export: what each device last reported, grouped by the five Cyber
// Essentials control themes. It is EVIDENCE INPUT for an assessor, not a certification.
import type { Ctx } from "./types.ts";
import { iso, parseJsonCol } from "./util.ts";

// obuntu-diag check id -> Cyber Essentials control theme
export const CONTROLS: Record<string, string[]> = {
  firewalls: ["CE-04"],
  secure_configuration: ["CE-05", "CE-06", "CE-07", "OS-01", "SY-01"],
  user_access_control: ["CE-08"],
  malware_protection: ["AV-01"],
  security_update_management: ["CE-01", "CE-02", "CE-03", "QL-01"],
};

type Verdict = "pass" | "fail" | "unknown";

export async function complianceReport(ctx: Ctx, tenantId: string, staleHours: number) {
  const { results } = await ctx.env.DB.prepare("SELECT * FROM devices WHERE tenant_id=? ORDER BY hostname LIMIT 5000").bind(tenantId).all();
  const t = await ctx.env.DB.prepare("SELECT name FROM tenants WHERE id=?").bind(tenantId).first<{ name: string }>();
  const latest = await ctx.env.DB.prepare("SELECT MAX(serial) AS m FROM policies WHERE tenant_id=?").bind(tenantId).first<{ m: number | null }>();
  const devices = results.map((r) => {
    const ck = parseJsonCol<{ checks?: { id: string; pass: boolean }[]; ce_status?: string; security_updates_pending?: number | null;
      updates_pending?: number | null; policy_serial?: number | null; policy_stale?: boolean | null; os_version?: string | null }>(r.last_checkin, {});
    const by = new Map((ck.checks ?? []).map((c) => [c.id, c.pass]));
    const controls: Record<string, Verdict> = {};
    for (const [k, ids] of Object.entries(CONTROLS)) {
      const seen = ids.filter((i) => by.has(i));
      controls[k] = !seen.length ? "unknown" : seen.every((i) => by.get(i)) ? "pass" : "fail";
    }
    const fresh = r.last_seen != null && ctx.now - Number(r.last_seen) <= staleHours * 3_600_000;
    const active = r.status === "active";
    const compliant = active && fresh && Object.values(controls).every((v) => v === "pass") &&
      ck.security_updates_pending === 0 && ck.policy_stale !== true;
    return {
      device_id: r.id as string, hostname: r.hostname as string, status: r.status as string, ring: r.ring as string,
      last_seen: r.last_seen ? iso(Number(r.last_seen)) : null, fresh, os_version: ck.os_version ?? null,
      ce_status: ck.ce_status ?? "unknown", security_updates_pending: ck.security_updates_pending ?? null,
      policy_serial: ck.policy_serial ?? null, policy_current: latest?.m ? (ck.policy_serial ?? 0) >= latest.m : null,
      controls, failed_checks: (ck.checks ?? []).filter((c) => !c.pass).map((c) => c.id), compliant,
    };
  });
  const live = devices.filter((d) => d.status === "active");
  return {
    generated: iso(ctx.now), org: t?.name ?? "", stale_after_hours: staleHours,
    summary: { devices: live.length, compliant: live.filter((d) => d.compliant).length,
      not_reporting: live.filter((d) => !d.fresh).length, revoked: devices.length - live.length },
    note: "Evidence input for a Cyber Essentials Plus assessment, built from what devices last reported. It is not a certificate and does not replace the assessor's own tests.",
    devices,
  };
}

const csvCell = (v: unknown) => {
  let s = v === null || v === undefined ? "" : String(v);
  if (/^[=+\-@\t\r]/.test(s)) s = "'" + s;                  // spreadsheet formula injection
  return /[",\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
};
export function toCsv(rep: Awaited<ReturnType<typeof complianceReport>>): string {
  const head = ["hostname", "status", "last_seen", "os_version", "ce_status", "security_updates_pending", "policy_serial",
    ...Object.keys(CONTROLS), "failed_checks", "compliant"];
  const rows = rep.devices.map((d) => [d.hostname, d.status, d.last_seen, d.os_version, d.ce_status, d.security_updates_pending,
    d.policy_serial, ...Object.keys(CONTROLS).map((k) => d.controls[k]), d.failed_checks.join(" "), d.compliant]);
  return [head, ...rows].map((r) => r.map(csvCell).join(",")).join("\n") + "\n";
}
