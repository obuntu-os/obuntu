-- Obuntu Cloud schema (D1 / SQLite). Every table that holds tenant data carries tenant_id and
-- every query in src/ filters on it. No personal data about users is stored: only device facts.
CREATE TABLE tenants (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  signing_mode TEXT NOT NULL CHECK (signing_mode IN ('service','byo')),
  signing_pub TEXT NOT NULL,            -- minisign public key line (what devices pin)
  signing_priv TEXT,                    -- service mode only: AES-GCM wrapped pkcs8 (null for byo)
  rings TEXT NOT NULL DEFAULT '{"standard":0}',   -- ring name -> hours of delay after publish
  next_serial INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE admins (
  id TEXT PRIMARY KEY,
  tenant_id TEXT NOT NULL REFERENCES tenants(id),
  issuer TEXT NOT NULL,
  sub TEXT,                             -- bound at first sign-in when invited by e-mail
  email TEXT,
  role TEXT NOT NULL CHECK (role IN ('owner','admin','viewer')),
  created_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX admins_sub ON admins(tenant_id, issuer, sub) WHERE sub IS NOT NULL;
CREATE INDEX admins_email ON admins(issuer, email);
CREATE TABLE join_codes (
  code_hash TEXT PRIMARY KEY,           -- sha256 of the code; the code itself is shown once
  tenant_id TEXT NOT NULL REFERENCES tenants(id),
  created_by TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  ring TEXT NOT NULL DEFAULT 'standard',
  groups TEXT NOT NULL DEFAULT '[]',
  used_at INTEGER,
  used_by_device TEXT
);
CREATE TABLE devices (
  id TEXT PRIMARY KEY,
  tenant_id TEXT NOT NULL REFERENCES tenants(id),
  hostname TEXT NOT NULL,
  pubkey TEXT NOT NULL,                 -- base64 raw Ed25519 public key (device-generated)
  ring TEXT NOT NULL,
  groups TEXT NOT NULL DEFAULT '[]',
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','revoked')),
  enrolled_at INTEGER NOT NULL,
  last_seen INTEGER,
  last_checkin TEXT                     -- the sanitised check-in JSON (see src/device.ts)
);
CREATE INDEX devices_tenant ON devices(tenant_id, status);
CREATE TABLE nonces (
  device_id TEXT NOT NULL,
  nonce TEXT NOT NULL,
  ts INTEGER NOT NULL,
  PRIMARY KEY (device_id, nonce)
);
CREATE TABLE policies (
  tenant_id TEXT NOT NULL REFERENCES tenants(id),
  serial INTEGER NOT NULL,
  body TEXT NOT NULL,                   -- exact signed bytes (JSON), never re-serialised
  signature TEXT NOT NULL,              -- minisign signature file text
  targets TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  created_by TEXT NOT NULL,
  PRIMARY KEY (tenant_id, serial)
);
CREATE TABLE device_actions (
  id TEXT PRIMARY KEY,
  tenant_id TEXT NOT NULL REFERENCES tenants(id),
  device_id TEXT NOT NULL REFERENCES devices(id),
  kind TEXT NOT NULL CHECK (kind IN ('lock','wipe_request')),
  requested_by TEXT NOT NULL,
  requested_at INTEGER NOT NULL,
  acked_at INTEGER
);
CREATE TABLE audit (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  tenant_id TEXT NOT NULL,
  at INTEGER NOT NULL,
  actor TEXT NOT NULL,
  action TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT ''
);
CREATE INDEX audit_tenant ON audit(tenant_id, id);
