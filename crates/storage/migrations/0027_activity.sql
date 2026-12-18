-- New attempts require a new grant. No picker path survives restart.
ALTER TABLE import_jobs ADD COLUMN retry_of TEXT REFERENCES import_jobs(id) ON DELETE SET NULL;
CREATE UNIQUE INDEX one_import_retry ON import_jobs(retry_of) WHERE retry_of IS NOT NULL;
CREATE INDEX imported_note ON import_jobs(note_id);
CREATE INDEX desktop_activity ON import_jobs(origin,updated_at);

-- One receipt for each known asset. A late outcome can only touch its own
-- operation. Do not retain download URLs, credentials or user paths.
CREATE TABLE activity_downloads (
    kind TEXT NOT NULL CHECK(kind IN ('speech','speakers','voices','text','search','media')),
    asset_id TEXT NOT NULL,
    operation_id TEXT NOT NULL UNIQUE,
    stage TEXT NOT NULL CHECK(stage IN ('running','interrupted','succeeded','failed')),
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (kind,asset_id)
) WITHOUT ROWID;
