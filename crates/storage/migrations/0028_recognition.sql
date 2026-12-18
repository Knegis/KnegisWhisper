-- Local recognition never writes directly into a meeting. Only the person
-- reviewing this exact operation may promote its candidate to the note.
CREATE TABLE note_recognition_jobs (
    note_id INTEGER PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    operation TEXT NOT NULL UNIQUE,
    storage_key TEXT NOT NULL,
    model TEXT NOT NULL,
    language TEXT NOT NULL,
    delete_after INTEGER NOT NULL CHECK(delete_after IN (0,1)),
    stage TEXT NOT NULL CHECK(stage IN ('processing','interrupted','failed','cancelled','ready','succeeded')),
    reason TEXT,
    candidate TEXT,
    audio_hash TEXT,
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CHECK((stage='ready')=(candidate IS NOT NULL)),
    CHECK((stage='ready')=(audio_hash IS NOT NULL))
);
CREATE UNIQUE INDEX one_local_recognition ON note_recognition_jobs(stage) WHERE stage='processing';

-- Scope the operation to the original attachment and a live note. A
-- restore from Trash must not revive discarded work.
CREATE TRIGGER forget_recognition_on_trash AFTER UPDATE OF trashed_at ON notes
WHEN NEW.trashed_at IS NOT NULL BEGIN
    DELETE FROM note_recognition_jobs WHERE note_id=NEW.id;
END;
CREATE TRIGGER forget_recognition_on_detach AFTER DELETE ON note_recordings BEGIN
    DELETE FROM note_recognition_jobs WHERE note_id=OLD.note_id AND stage<>'succeeded';
END;
CREATE TRIGGER forget_recognition_on_replacement AFTER UPDATE OF storage_key ON note_recordings BEGIN
    DELETE FROM note_recognition_jobs WHERE note_id=NEW.note_id AND stage<>'succeeded';
END;
CREATE TRIGGER forget_recognition_on_insert_intent AFTER INSERT ON note_recording_state
WHEN NEW.status IN ('delete-pending','delete-failed','deleted') BEGIN
    DELETE FROM note_recognition_jobs WHERE note_id=NEW.note_id AND stage<>'succeeded';
END;
CREATE TRIGGER forget_recognition_on_update_intent AFTER UPDATE ON note_recording_state
WHEN NEW.status IN ('delete-pending','delete-failed','deleted') BEGIN
    DELETE FROM note_recognition_jobs WHERE note_id=NEW.note_id AND stage<>'succeeded';
END;

-- The original transcript and speaker names must still be the version
-- under review. Edits to personal notes, folder or title remain independent.
CREATE TRIGGER changed_recognition_source AFTER UPDATE OF transcript, transcribed_by ON notes
WHEN NEW.transcript IS NOT OLD.transcript OR NEW.transcribed_by IS NOT OLD.transcribed_by BEGIN
    UPDATE note_recognition_jobs SET stage='failed', reason='changed', candidate=NULL, audio_hash=NULL,
        updated_at=CURRENT_TIMESTAMP
    WHERE note_id=NEW.id AND stage IN ('processing','ready');
END;
CREATE TRIGGER changed_recognition_names_insert AFTER INSERT ON speaker_mappings BEGIN
    UPDATE note_recognition_jobs SET stage='failed', reason='changed', candidate=NULL, audio_hash=NULL,
        updated_at=CURRENT_TIMESTAMP
    WHERE note_id=NEW.note_id AND stage IN ('processing','ready');
END;
CREATE TRIGGER changed_recognition_names_update AFTER UPDATE ON speaker_mappings BEGIN
    UPDATE note_recognition_jobs SET stage='failed', reason='changed', candidate=NULL, audio_hash=NULL,
        updated_at=CURRENT_TIMESTAMP
    WHERE note_id=NEW.note_id AND stage IN ('processing','ready');
END;
CREATE TRIGGER changed_recognition_names_delete AFTER DELETE ON speaker_mappings BEGIN
    UPDATE note_recognition_jobs SET stage='failed', reason='changed', candidate=NULL, audio_hash=NULL,
        updated_at=CURRENT_TIMESTAMP
    WHERE note_id=OLD.note_id AND stage IN ('processing','ready');
END;
