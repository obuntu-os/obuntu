// The policy sections the web console edits, mirrored from enterprise/policy.py SCHEMA_KEYS and
// ENUMS (a test compares the key lists, so a drift fails the build). The device engine stays the
// authority: this only gives the editor its fields and lets "plan" warn about keys a device will drop.
export type FieldType = "bool" | "int" | "enum" | "str" | "list[str]" | "json" | "pem";
export interface Field { key: string; type: FieldType; label: string; options?: string[]; min?: number; max?: number; hint?: string }
export interface Section { id: string; label: string; hint: string; fields: Field[]; perm?: boolean }

export const POLICY_SCHEMA: Section[] = [
  { id: "lock", label: "Locked settings", hint: "Obuntu settings people on these computers cannot change.",
    fields: [{ key: "keys", type: "list[str]", label: "Locked setting names", hint: "one per line" }] },
  { id: "screen", label: "Screen lock", hint: "Lock the screen when idle.", fields: [
    { key: "lock_after_seconds", type: "int", label: "Lock after (seconds)", min: 30, max: 3600 },
    { key: "require_password_on_resume", type: "bool", label: "Ask for the password when waking" }] },
  { id: "usb", label: "USB storage", hint: "Control USB drives.", fields: [
    { key: "storage", type: "enum", label: "USB storage", options: ["allow", "audit", "block"] },
    { key: "allow", type: "list[str]", label: "Allowed devices (vendor:product)", hint: "one per line, e.g. 0951:1666" }] },
  { id: "firewall", label: "Firewall", hint: "Network firewall on every computer.", fields: [
    { key: "enabled", type: "bool", label: "Firewall on" },
    { key: "default_incoming", type: "enum", label: "Incoming traffic", options: ["deny", "reject", "allow"] },
    { key: "allow", type: "json", label: "Allowed services (rules)", hint: "JSON list" }] },
  { id: "apt", label: "Software sources", hint: "Where software may come from.", fields: [
    { key: "sources", type: "json", label: "Extra sources", hint: "JSON list" },
    { key: "allowed_origins", type: "list[str]", label: "Allowed origins", hint: "one per line" },
    { key: "remove_unlisted", type: "bool", label: "Remove sources that are not listed" }] },
  { id: "ai", label: "Obuntu AI", hint: "What Obuntu AI may do.", fields: [
    { key: "mode", type: "enum", label: "AI mode", options: ["local", "hybrid", "cloud"] },
    { key: "allow_cloud_providers", type: "bool", label: "Allow cloud AI" },
    { key: "approved_cloud_providers", type: "list[str]", label: "Approved cloud AI providers", hint: "one per line" },
    { key: "allow_subscriptions", type: "bool", label: "Allow sign-in with a personal AI plan" },
    { key: "computer_control", type: "bool", label: "Allow computer control" },
    { key: "allow_mcp_control", type: "bool", label: "Allow control through MCP" },
    { key: "allow_remembered_grants", type: "bool", label: "Allow remembered permissions" },
    { key: "allow_secret_requests", type: "bool", label: "Allow AI to ask for secrets" },
    { key: "allow_phone_companion", type: "bool", label: "Allow the phone companion" },
    { key: "allow_cloud_screenshots", type: "bool", label: "Allow screenshots to cloud AI" },
    { key: "allow_problem_reports", type: "bool", label: "Allow problem reports to AI" }] },
  { id: "voice", label: "Voice", hint: "Dictation.", fields: [{ key: "cloud_dictation", type: "bool", label: "Allow cloud dictation" }] },
  { id: "browser", label: "Browser", hint: "Home page and extensions.", fields: [
    { key: "homepage", type: "str", label: "Home page" },
    { key: "chromium_extension_allowlist", type: "list[str]", label: "Allowed Chromium extensions", hint: "one per line" },
    { key: "firefox_extension_allowlist", type: "list[str]", label: "Allowed Firefox extensions", hint: "one per line" },
    { key: "block_other_extensions", type: "bool", label: "Block all other extensions" },
    { key: "chromium_policies", type: "json", label: "More Chromium policies", hint: "JSON object" },
    { key: "firefox_policies", type: "json", label: "More Firefox policies", hint: "JSON object" }] },
  { id: "wifi_8021x", label: "Work Wi-Fi (802.1X)", hint: "WPA2/WPA3-Enterprise. Passwords are never in a policy.", fields: [
    { key: "ssid", type: "str", label: "Network name (SSID)" },
    { key: "eap", type: "enum", label: "EAP method", options: ["peap", "ttls"] },
    { key: "phase2", type: "enum", label: "Inner method", options: ["mschapv2", "pap"] },
    { key: "ca_cert_pem", type: "pem", label: "Server certificate (PEM)" },
    { key: "server_name", type: "str", label: "Server name" },
    { key: "anonymous_identity", type: "str", label: "Anonymous identity" }] },
  { id: "permissions", label: "Permissions", hint: "Who may do what on a computer, by role: Administrator, Helpdesk, User.", perm: true, fields: [
    { key: "groups", type: "json", label: "Group names per role" },
    { key: "members", type: "json", label: "Named users per role (Cloud: local user names)" },
    { key: "roles", type: "json", label: "What each role may do" },
    { key: "helpdesk_actions", type: "list[str]", label: "Approved help-desk actions", hint: "one per line" },
    { key: "ssh_login_groups", type: "list[str]", label: "Groups that may sign in over SSH", hint: "one per line" },
    { key: "rdp_login_groups", type: "list[str]", label: "Groups that may use remote desktop", hint: "one per line" },
    { key: "ssh_keep_local_admins", type: "bool", label: "Keep local administrators able to sign in over SSH" }] },
];

export const SCHEMA_KEYS: Record<string, string[]> = Object.fromEntries(POLICY_SCHEMA.map((s) => [s.id, s.fields.map((f) => f.key)]));

/** Problems with one section's values: hard errors (wrong type) and warnings (key a device will drop). */
export function checkSection(sec: Section, v: Record<string, unknown>): { errors: string[]; warnings: string[] } {
  const errors: string[] = [], warnings: string[] = [];
  const byKey = new Map(sec.fields.map((f) => [f.key, f]));
  for (const [k, val] of Object.entries(v)) {
    const f = byKey.get(k);
    const where = `[${sec.id}] ${k}`;
    if (!f) { warnings.push(`${where} is not a setting this version of Obuntu knows; a computer will ignore it`); continue; }
    const t = f.type;
    if (t === "bool" && typeof val !== "boolean") errors.push(`${where} must be true or false`);
    else if (t === "int" && !(Number.isInteger(val) && (f.min === undefined || (val as number) >= f.min) && (f.max === undefined || (val as number) <= f.max)))
      errors.push(`${where} must be a whole number${f.min !== undefined ? ` from ${f.min} to ${f.max}` : ""}`);
    else if (t === "enum" && !(f.options ?? []).includes(String(val))) errors.push(`${where} must be one of ${(f.options ?? []).join(", ")}`);
    else if ((t === "str" || t === "pem") && (typeof val !== "string" || val.length > 20000)) errors.push(`${where} must be text`);
    else if (t === "list[str]" && !(Array.isArray(val) && val.length <= 200 && val.every((x) => typeof x === "string" && x.length <= 300))) errors.push(`${where} must be a list of text values`);
    else if (t === "json" && (val === null || typeof val !== "object")) errors.push(`${where} must be a list or table`);
  }
  if (sec.perm) errors.push(...checkPermissions(v));
  return { errors, warnings };
}

// ---- [permissions]: mirror of enterprise/permissions.py (ROLES, CAPS, SUDO_LEVELS, HELPDESK_ACTIONS, validate) ----
export const PERM = {
  roles: ["admin", "helpdesk", "user"],
  roleLabel: { admin: "Administrator", helpdesk: "Helpdesk", user: "User" } as Record<string, string>,
  defaultGroups: { admin: "Obuntu Admins", helpdesk: "Obuntu Helpdesk", user: "Users" } as Record<string, string>,
  sudoLevels: ["full", "approved", "none"],
  defaultSudo: { admin: "full", helpdesk: "approved", user: "none" } as Record<string, string>,
  caps: [
    ["apps", "Install and remove apps", "polkit", [1, 1, 0]], ["updates", "Install system and firmware updates", "polkit", [1, 1, 0]],
    ["network", "Change network settings", "polkit", [1, 1, 0]], ["vpn", "Add your own VPN and Wi-Fi connections", "polkit", [1, 1, 1]],
    ["printers", "Add and remove printers", "polkit", [1, 1, 0]], ["usb_storage", "Use USB drives and external disks", "polkit", [1, 1, 1]],
    ["secure_boot", "Change Secure Boot and firmware configuration", "polkit", [1, 0, 0]], ["virtual_machines", "Manage virtual machines", "polkit", [1, 1, 0]],
    ["camera", "Use the camera", "obuntu", [1, 1, 1]], ["microphone", "Use the microphone", "obuntu", [1, 1, 1]],
    ["screen_sharing", "Share your screen", "obuntu", [1, 1, 1]], ["phone_companion", "Use the phone companion", "obuntu", [1, 1, 1]],
    ["ai_cloud", "Use cloud AI", "obuntu", [1, 1, 1]], ["ai_computer_use", "Let AI use the computer", "obuntu", [1, 0, 1]],
  ].map(([key, label, how, d]) => ({ key, label, how, default: { admin: !!(d as number[])[0], helpdesk: !!(d as number[])[1], user: !!(d as number[])[2] } })) as
    { key: string; label: string; how: string; default: Record<string, boolean> }[],
  helpdeskActions: [["diagnostics", "Run diagnostics and read logs", 1], ["updates", "Check for and install updates", 1], ["network", "Restart networking and clear DNS", 1],
    ["printers", "Restart printing", 1], ["directory", "Refresh directory sign-in", 1], ["policy", "Re-fetch and apply policy", 1], ["reboot", "Restart the computer", 0]]
    .map(([key, label, on]) => ({ key, label, default: !!on })) as { key: string; label: string; default: boolean }[],
};
const GROUP_RE = /^[A-Za-z0-9][A-Za-z0-9 ._@-]{0,62}$/, USER_RE = /^[A-Za-z_][A-Za-z0-9_.@-]{0,63}$/;
const isObj = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);

export function checkPermissions(sec: Record<string, unknown>): string[] {
  const err: string[] = [];
  const roles = PERM.roles, capKeys = PERM.caps.map((c) => c.key);
  if (sec.groups !== undefined) {
    if (!isObj(sec.groups)) err.push("[permissions] groups must be a table (admin, helpdesk, user)");
    else for (const [r, n] of Object.entries(sec.groups)) {
      if (!roles.includes(r)) err.push(`[permissions] groups.${r}: unknown role (admin, helpdesk, user)`);
      else if (typeof n !== "string" || !GROUP_RE.test(n)) err.push(`[permissions] groups.${r} must be a group name (letters, digits, space . _ @ -)`);
    }
  }
  if (sec.members !== undefined) {
    if (!isObj(sec.members)) err.push("[permissions] members must be a table (role to list of user names)");
    else for (const [r, l] of Object.entries(sec.members)) {
      if (r !== "admin" && r !== "helpdesk") err.push(`[permissions] members.${r}: only admin and helpdesk have named members`);
      else if (!Array.isArray(l) || !l.every((u) => typeof u === "string" && USER_RE.test(u))) err.push(`[permissions] members.${r} must be a list of user names`);
    }
  }
  if (sec.roles !== undefined) {
    if (!isObj(sec.roles)) err.push("[permissions] roles must be a table");
    else for (const [r, caps] of Object.entries(sec.roles)) {
      if (!roles.includes(r)) { err.push(`[permissions] roles.${r}: unknown role (admin, helpdesk, user)`); continue; }
      if (!isObj(caps)) { err.push(`[permissions] roles.${r} must be a table`); continue; }
      for (const [k, v] of Object.entries(caps)) {
        if (k === "sudo") {
          if (!PERM.sudoLevels.includes(String(v))) err.push(`[permissions] roles.${r}.sudo must be one of ${PERM.sudoLevels.join(", ")}`);
          else if (r === "user" && v !== "none") err.push("[permissions] roles.user.sudo must be none: put people in the helpdesk or admin group instead");
        } else if (!capKeys.includes(k)) err.push(`[permissions] roles.${r}.${k}: unknown capability`);
        else if (typeof v !== "boolean") err.push(`[permissions] roles.${r}.${k} must be true or false`);
      }
    }
  }
  for (const k of ["ssh_login_groups", "rdp_login_groups"]) {
    const v = sec[k];
    if (v !== undefined && !(Array.isArray(v) && v.every((x) => typeof x === "string" && GROUP_RE.test(x)))) err.push(`[permissions] ${k} must be a list of group names`);
  }
  if (Array.isArray(sec.helpdesk_actions)) for (const a of sec.helpdesk_actions)
    if (!PERM.helpdeskActions.some((x) => x.key === a)) err.push(`[permissions] helpdesk_actions: unknown action ${JSON.stringify(a)}`);
  return err;
}
