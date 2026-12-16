// Sign an administrator in with their DIRECTORY (Samba AD) password: one LDAPS simple bind as
// user@REALM through ldapsearch (package ldap-utils), which also returns the groups. The password goes
// to the helper on stdin (never on a command line, never logged); arguments are a fixed list
// (no shell) built from a user name that has already passed a strict pattern.
import { execFile } from "node:child_process";
import type { DirectoryUser } from "../src/web.ts";

export interface DirCfg { realm: string; uri: string; caFile?: string; ldapsearch?: string; baseDn?: string }

export const baseDnOf = (realm: string) => realm.toLowerCase().split(".").map((p) => `DC=${p}`).join(",");

export function parseLdif(out: string): { groups: string[]; mail: string } {
  const groups: string[] = []; let mail = "";
  for (const line of out.replace(/\n /g, "").split("\n")) {
    const m = /^(memberOf|mail): (.+)$/.exec(line);
    if (!m) continue;
    if (m[1] === "mail") mail = m[2].trim();
    else { const cn = /^CN=((?:\\.|[^,])+)/i.exec(m[2]); if (cn) groups.push(cn[1].replace(/\\(.)/g, "$1")); }
  }
  return { groups, mail };
}

export function makeDirAuth(cfg: DirCfg) {
  return (username: string, password: string): Promise<DirectoryUser | null> => new Promise((resolve) => {
    const sam = username.split("@")[0];
    if (!/^[A-Za-z0-9._-]{1,64}$/.test(sam)) return resolve(null);
    const bindAs = `${sam}@${cfg.realm.toUpperCase()}`;
    const args = ["-LLL", "-x", "-H", cfg.uri, "-D", bindAs, "-y", "/dev/stdin", "-o", "nettimeout=8", "-b", cfg.baseDn ?? baseDnOf(cfg.realm),
      `(sAMAccountName=${sam})`, "memberOf", "mail"];
    const env = { PATH: "/usr/bin:/bin", ...(cfg.caFile ? { LDAPTLS_CACERT: cfg.caFile } : {}) };
    const child = execFile(cfg.ldapsearch ?? "/usr/bin/ldapsearch", args, { env, timeout: 12_000, maxBuffer: 256 * 1024 }, (err, stdout) => {
      if (err) return resolve(null);                           // wrong password, unreachable, anything: no sign-in
      const r = parseLdif(String(stdout));
      resolve({ username: sam, email: r.mail, groups: r.groups });
    });
    child.stdin?.on("error", () => {});
    child.stdin?.end(password + "\n");
  });
}
