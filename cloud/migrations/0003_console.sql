-- Web console: server-side sessions (the cookie holds a random id; only its hash is stored here)
-- and a small fixed-window rate limiter. No personal data beyond the admin's own sign-in identity.
CREATE TABLE sessions (
  id_hash TEXT PRIMARY KEY,
  issuer TEXT NOT NULL,
  sub TEXT NOT NULL,
  email TEXT NOT NULL DEFAULT '',
  csrf TEXT NOT NULL,
  via TEXT NOT NULL,                    -- oidc | access | directory
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  last_seen INTEGER NOT NULL
);
CREATE INDEX sessions_expiry ON sessions(expires_at);
CREATE TABLE rate_limits (
  k TEXT NOT NULL,
  win INTEGER NOT NULL,
  n INTEGER NOT NULL,
  at INTEGER NOT NULL,
  PRIMARY KEY (k, win)
);
