-- Claims and attachments are complementary states of one recording. The
-- check must run inside the write statement, including after a long copy.
CREATE TRIGGER reject_claimed_recording BEFORE INSERT ON note_recordings
WHEN EXISTS (SELECT 1 FROM meeting_provisional_notes
              WHERE note_id = NEW.note_id OR storage_key = NEW.storage_key)
BEGIN
  SELECT RAISE(ABORT, 'Finish or recover this meeting in Meetings before attaching another recording.');
END;

CREATE TRIGGER reject_attached_claim BEFORE INSERT ON meeting_provisional_notes
WHEN EXISTS (SELECT 1 FROM note_recordings
              WHERE note_id = NEW.note_id OR storage_key = NEW.storage_key)
BEGIN
  SELECT RAISE(ABORT, 'This recording already belongs to a note.');
END;

-- A confirmed recovery deletion can lose its final database commit after
-- unlink. Record the exact claim so restart can finish only that deletion.
CREATE TABLE pending_recording_deletions (
    storage_key TEXT PRIMARY KEY,
    note_id INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE
);
