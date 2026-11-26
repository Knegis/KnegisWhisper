-- Establish cache ownership only during a native grant or authenticated sync.
-- Older profiles are bound on their next sync. An imported settings marker
-- alone cannot establish ownership of calendars or events.
CREATE TABLE calendar_cache_bindings (
    provider TEXT PRIMARY KEY CHECK (provider IN ('google', 'microsoft')),
    account_email TEXT NOT NULL
);
