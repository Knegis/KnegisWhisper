-- A stopped meeting's note exists before its whole-recording pass finishes.
-- The claim keeps recovery pointed at that note until the recording is attached.
CREATE TABLE meeting_provisional_notes (
    storage_key TEXT PRIMARY KEY,
    note_id INTEGER NOT NULL UNIQUE REFERENCES notes(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
