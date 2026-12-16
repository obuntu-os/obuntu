// Administrator roles and what each may do. ONE table; every admin route names the capability it
// needs and `member()` in admin.ts refuses the call before any handler code runs.
//
//   owner     everything, including who the administrators are
//   admin     everything about devices and policy; cannot manage administrators
//   helpdesk  look at devices and compliance, hand out join codes, lock a screen; no policy, no
//             wipe, no revoking, no changing which group (permissions) a device is in
//   auditor   read-only, including the audit log and the signed policies (for evidence)
import { HttpError, type Role } from "./types.ts";

export const ROLES: Role[] = ["owner", "admin", "helpdesk", "auditor"];

export type Cap =
  | "tenant.read" | "devices.read" | "compliance.read" | "audit.read" | "policy.read" | "admins.read"
  | "joincode.create" | "device.lock" | "device.wipe_request" | "device.update" | "device.revoke"
  | "policy.publish" | "rings.set" | "admins.manage";

const ALL: Role[] = ["owner", "admin", "helpdesk", "auditor"];
const OA: Role[] = ["owner", "admin"];
export const CAPS: Record<Cap, Role[]> = {
  "tenant.read": ALL, "devices.read": ALL, "compliance.read": ALL,
  "audit.read": ["owner", "admin", "auditor"], "policy.read": ["owner", "admin", "auditor"],
  "admins.read": ["owner", "admin", "auditor"],
  "joincode.create": ["owner", "admin", "helpdesk"], "device.lock": ["owner", "admin", "helpdesk"],
  "device.wipe_request": OA, "device.update": OA, "device.revoke": OA,
  "policy.publish": OA, "rings.set": OA, "admins.manage": ["owner"],
};

/** "viewer" is the pre-roles name for read-only: it is an auditor. */
export function normaliseRole(v: unknown): Role | null {
  if (v === "viewer") return "auditor";
  return typeof v === "string" && (ROLES as string[]).includes(v) ? (v as Role) : null;
}

export const can = (role: Role, cap: Cap): boolean => CAPS[cap].includes(role);

export function require_(role: Role, cap: Cap): void {
  if (can(role, cap)) return;
  // Keep the old codes the API already returned so clients do not break.
  throw new HttpError(403, cap === "admins.manage" ? "owner_only" : role === "auditor" ? "read_only" : "forbidden",
    `the ${role} role cannot do this (${cap})`);
}

export function matrix(): Record<string, Role[]> {
  return Object.fromEntries(Object.entries(CAPS)) as Record<string, Role[]>;
}
