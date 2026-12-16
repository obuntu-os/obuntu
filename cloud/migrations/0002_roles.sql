-- Roles: owner / admin / helpdesk / auditor. The earlier read-only 'viewer' becomes 'auditor'.
-- SQLite cannot alter a CHECK constraint, so the table is rebuilt (same columns, same indexes).
CREATE TABLE admins_new (
  id TEXT PRIMARY KEY,
  tenant_id TEXT NOT NULL REFERENCES tenants(id),
  issuer TEXT NOT NULL,
  sub TEXT,
  email TEXT,
  role TEXT NOT NULL CHECK (role IN ('owner','admin','helpdesk','auditor')),
  created_at INTEGER NOT NULL
);
INSERT INTO admins_new SELECT id, tenant_id, issuer, sub, email,
  CASE role WHEN 'viewer' THEN 'auditor' ELSE role END, created_at FROM admins;
DROP TABLE admins;
ALTER TABLE admins_new RENAME TO admins;
CREATE UNIQUE INDEX admins_sub ON admins(tenant_id, issuer, sub) WHERE sub IS NOT NULL;
CREATE INDEX admins_email ON admins(issuer, email);
