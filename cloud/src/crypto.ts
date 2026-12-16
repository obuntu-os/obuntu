// Web Crypto helpers: hashing, Ed25519 (device auth + minisign-compatible policy signatures),
// AES-GCM wrapping of tenant keys. Works in Workers and Node (tests).
const te = new TextEncoder();
const td = new TextDecoder();

export const utf8 = (s: string) => te.encode(s);
export const fromUtf8 = (b: Uint8Array) => td.decode(b);

export function b64(bytes: Uint8Array): string {
  let s = "";
  for (const c of bytes) s += String.fromCharCode(c);
  return btoa(s);
}
export function unb64(s: string): Uint8Array {
  const t = s.trim();
  if (!/^[A-Za-z0-9+/]*={0,2}$/.test(t)) throw new Error("not base64");
  const bin = atob(t);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}
export function unb64url(s: string): Uint8Array {
  return unb64(s.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (s.length % 4)) % 4));
}
export const hex = (b: Uint8Array) => [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
export const concat = (...p: Uint8Array[]) => {
  const out = new Uint8Array(p.reduce((n, x) => n + x.length, 0));
  let o = 0;
  for (const x of p) { out.set(x, o); o += x.length; }
  return out;
};

export async function sha256hex(data: string | Uint8Array): Promise<string> {
  const d = typeof data === "string" ? utf8(data) : data;
  return hex(new Uint8Array(await crypto.subtle.digest("SHA-256", d)));
}

export function randomBytes(n: number): Uint8Array {
  return crypto.getRandomValues(new Uint8Array(n));
}
export const randomId = () => hex(randomBytes(16));

const CODE_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";   // no 0/O/1/I
/** 16 characters (80 bits) as XXXX-XXXX-XXXX-XXXX. */
export function newJoinCode(): string {
  const r = randomBytes(16);
  const c = [...r].map((x) => CODE_ALPHABET[x % 32]).join("");
  return c.match(/.{4}/g)!.join("-");
}
export const normaliseCode = (s: string) => s.toUpperCase().replace(/[^A-Z0-9]/g, "");

export function timingSafeEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let d = 0;
  for (let i = 0; i < a.length; i++) d |= a[i] ^ b[i];
  return d === 0;
}

// ---------------------------------------------------------------- Ed25519

export async function ed25519Verify(pub: Uint8Array, sig: Uint8Array, msg: Uint8Array): Promise<boolean> {
  if (pub.length !== 32 || sig.length !== 64) return false;
  try {
    const key = await crypto.subtle.importKey("raw", pub, { name: "Ed25519" }, false, ["verify"]);
    return await crypto.subtle.verify({ name: "Ed25519" }, key, sig, msg);
  } catch {
    return false;
  }
}

export async function ed25519Generate(): Promise<{ pub: Uint8Array; pkcs8: Uint8Array }> {
  const kp = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])) as CryptoKeyPair;
  return {
    pub: new Uint8Array((await crypto.subtle.exportKey("raw", kp.publicKey)) as ArrayBuffer),
    pkcs8: new Uint8Array((await crypto.subtle.exportKey("pkcs8", kp.privateKey)) as ArrayBuffer),
  };
}

export async function ed25519Sign(pkcs8: Uint8Array, msg: Uint8Array): Promise<Uint8Array> {
  const key = await crypto.subtle.importKey("pkcs8", pkcs8, { name: "Ed25519" }, false, ["sign"]);
  return new Uint8Array(await crypto.subtle.sign({ name: "Ed25519" }, key, msg));
}

// ---------------------------------------------------------------- key wrapping (AES-GCM)

async function masterKey(masterB64: string): Promise<CryptoKey> {
  const raw = unb64(masterB64);
  if (raw.length !== 32) throw new Error("MASTER_KEY must be 32 bytes (base64)");
  return crypto.subtle.importKey("raw", raw, "AES-GCM", false, ["encrypt", "decrypt"]);
}
export async function wrapKey(masterB64: string, secret: Uint8Array, aad: string): Promise<string> {
  const iv = randomBytes(12);
  const ct = new Uint8Array(await crypto.subtle.encrypt({ name: "AES-GCM", iv, additionalData: utf8(aad) },
    await masterKey(masterB64), secret));
  return b64(concat(iv, ct));
}
export async function unwrapKey(masterB64: string, wrapped: string, aad: string): Promise<Uint8Array> {
  const all = unb64(wrapped);
  return new Uint8Array(await crypto.subtle.decrypt({ name: "AES-GCM", iv: all.slice(0, 12), additionalData: utf8(aad) },
    await masterKey(masterB64), all.slice(12)));
}

// ---------------------------------------------------------------- minisign (legacy "Ed" mode)
// Clients verify with enterprise/policy.py, which accepts "Ed" (sign the message) and "ED"
// (sign BLAKE2b-512 of it). Web Crypto has no BLAKE2b, so the service signs and verifies "Ed" only
// (`minisign -S -l` produces it).

export function minisignPubLine(keyId: Uint8Array, pub: Uint8Array): string {
  return b64(concat(utf8("Ed"), keyId, pub));
}
export function parseMinisignPub(text: string): { keyId: Uint8Array; pub: Uint8Array } {
  const lines = text.trim().split(/\r?\n/).map((l) => l.trim()).filter((l) => l && !l.toLowerCase().startsWith("untrusted comment:"));
  if (lines.length !== 1) throw new Error("public key must be one base64 line");
  const raw = unb64(lines[0]);
  if (raw.length !== 42 || raw[0] !== 0x45 || raw[1] !== 0x64) throw new Error("not a minisign Ed25519 public key");
  return { keyId: raw.slice(2, 10), pub: raw.slice(10) };
}
/** Same fingerprint format as obuntu-policy: KEYID-HEX (as minisign prints it) / sha256:<16 hex>. */
export async function minisignFingerprint(line: string): Promise<string> {
  const { keyId, pub } = parseMinisignPub(line);
  return `${hex(keyId.slice().reverse()).toUpperCase()} / sha256:${(await sha256hex(pub)).slice(0, 16)}`;
}

export async function newSigningKey(): Promise<{ pubLine: string; pkcs8: Uint8Array }> {
  const { pub, pkcs8 } = await ed25519Generate();
  return { pubLine: minisignPubLine(randomBytes(8), pub), pkcs8 };
}

export async function minisignSign(pkcs8: Uint8Array, pubLine: string, data: Uint8Array, trustedComment: string): Promise<string> {
  const { keyId } = parseMinisignPub(pubLine);
  const sig = await ed25519Sign(pkcs8, data);
  const global = await ed25519Sign(pkcs8, concat(sig, utf8(trustedComment)));
  return [
    "untrusted comment: signature from Obuntu Cloud",
    b64(concat(utf8("Ed"), keyId, sig)),
    `trusted comment: ${trustedComment}`,
    b64(global),
    "",
  ].join("\n");
}

export async function minisignVerify(data: Uint8Array, sigText: string, pubLine: string): Promise<{ trustedComment: string }> {
  const { keyId, pub } = parseMinisignPub(pubLine);
  const lines = sigText.replace(/\r/g, "").split("\n").filter((l) => l.trim());
  if (lines.length < 4 || !lines[0].startsWith("untrusted comment:") || !lines[2].startsWith("trusted comment: "))
    throw new Error("signature is not in minisign format");
  const raw = unb64(lines[1]);
  if (raw.length !== 74) throw new Error("bad signature");
  if (raw[0] !== 0x45) throw new Error("prehashed (ED) signatures are not supported here: sign with `minisign -S -l`");
  if (raw[1] !== 0x64) throw new Error("unsupported signature algorithm");
  if (!timingSafeEqual(raw.slice(2, 10), keyId)) throw new Error("signed by a different key");
  const sig = raw.slice(10);
  const tc = lines[2].slice("trusted comment: ".length);
  if (!(await ed25519Verify(pub, sig, data))) throw new Error("signature does not match the policy");
  if (!(await ed25519Verify(pub, unb64(lines[3]), concat(sig, utf8(tc))))) throw new Error("trusted comment signature is invalid");
  return { trustedComment: tc };
}
