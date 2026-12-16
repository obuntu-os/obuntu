// Prints a signed bundle made by the service's signing code, for the Python client to verify.
import { minisignSign, newSigningKey, utf8 } from "../src/crypto.ts";
const k = await newSigningKey();
const now = Date.now();
const bundle = JSON.stringify({ schema: 1, org: "Example Ltd", serial: 7, issued: new Date(now).toISOString().replace(/\.\d+Z$/, "Z"),
  expires: new Date(now + 30 * 864e5).toISOString().replace(/\.\d+Z$/, "Z"), targets: [], screen: { lock_after_seconds: 300 } });
console.log(JSON.stringify({ pubkey: k.pubLine, bundle, signature: await minisignSign(k.pkcs8, k.pubLine, utf8(bundle), "obuntu-cloud serial=7") }));
