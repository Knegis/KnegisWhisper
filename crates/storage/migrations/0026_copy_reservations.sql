-- A WAV copied for an attachment or import must never appear as an
-- interrupted meeting. Publishing the recording consumes its reservation
-- inside the same transaction, including the import job result.
CREATE TABLE recording_copy_reservations (
    storage_key TEXT PRIMARY KEY NOT NULL
) WITHOUT ROWID;

CREATE TRIGGER consume_recording_copy AFTER INSERT ON note_recordings
BEGIN
    DELETE FROM recording_copy_reservations WHERE storage_key=NEW.storage_key;
END;
