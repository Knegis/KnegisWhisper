-- The cancellation marker can outlive the transaction or the recording.
-- One opaque receipt survives a later note purge so replay cannot resurrect it.
CREATE TABLE meeting_discard_receipts (
    operation_id TEXT PRIMARY KEY NOT NULL,
    note_id INTEGER REFERENCES notes(id) ON DELETE SET NULL
) WITHOUT ROWID;
