-- KNEG-538: search finds what a named speaker said. note_segments_fts (0008)
-- indexed each transcript row's words and nothing about who said them, so
-- "Anna budget" found nothing unless somebody said "Anna".
--
-- The index gets a second column, the row's speaker name, and is refilled.
-- The name is the one the Transcript tab shows when a person gave one: a
-- name typed on the segment itself (speakerName, unless it is a generated
-- placeholder), or else the name given to the segment's label in
-- speaker_mappings. "You", "Others" and "Speaker 2" are not names and are
-- not indexed, so a row nobody named has no speaker here.
--
-- Names live in speaker_mappings, not in the transcript, so a rename has to
-- re-index its note's rows: the three triggers on speaker_mappings do. They
-- rewrite one note's range, as a transcript rewrite does. Rowids, the
-- tokenizer and the rules for which segments are rows are 0008's, unchanged.
DROP TRIGGER note_segments_fts_insert;
DROP TRIGGER note_segments_fts_update;
DROP TRIGGER note_segments_fts_delete;
DROP TABLE note_segments_fts;
CREATE VIRTUAL TABLE note_segments_fts USING fts5(text, speaker, tokenize = 'unicode61 remove_diacritics 0');

INSERT INTO note_segments_fts(rowid, text, speaker)
SELECT notes.id * 1048576 + segment.key, json_extract(segment.value, '$.text'), CASE WHEN json_type(segment.value, '$.speakerName') = 'text' AND trim(json_extract(segment.value, '$.speakerName')) != '' AND COALESCE(json_type(segment.value, '$.speakerIsPlaceholder'), 'false') != 'true' THEN substr(json_extract(segment.value, '$.speakerName'), 1, 256) WHEN json_type(segment.value, '$.speaker') = 'text' THEN (SELECT substr(display_name, 1, 256) FROM speaker_mappings WHERE note_id = notes.id AND speaker_id = json_extract(segment.value, '$.speaker')) END
FROM notes, json_each(CASE WHEN json_valid(notes.transcript) THEN CASE WHEN json_type(notes.transcript) = 'array' THEN notes.transcript END END) AS segment
WHERE segment.type = 'object' AND json_type(segment.value, '$.text') = 'text'
  AND segment.key < 1048576 AND notes.id BETWEEN 1 AND 8796093022207;

CREATE TRIGGER note_segments_fts_insert AFTER INSERT ON notes BEGIN
    INSERT INTO note_segments_fts(rowid, text, speaker)
    SELECT new.id * 1048576 + segment.key, json_extract(segment.value, '$.text'), CASE WHEN json_type(segment.value, '$.speakerName') = 'text' AND trim(json_extract(segment.value, '$.speakerName')) != '' AND COALESCE(json_type(segment.value, '$.speakerIsPlaceholder'), 'false') != 'true' THEN substr(json_extract(segment.value, '$.speakerName'), 1, 256) WHEN json_type(segment.value, '$.speaker') = 'text' THEN (SELECT substr(display_name, 1, 256) FROM speaker_mappings WHERE note_id = new.id AND speaker_id = json_extract(segment.value, '$.speaker')) END
    FROM json_each(CASE WHEN json_valid(new.transcript) THEN CASE WHEN json_type(new.transcript) = 'array' THEN new.transcript END END) AS segment
    WHERE segment.type = 'object' AND json_type(segment.value, '$.text') = 'text'
      AND segment.key < 1048576 AND new.id BETWEEN 1 AND 8796093022207;
END;

CREATE TRIGGER note_segments_fts_update AFTER UPDATE OF id, transcript ON notes BEGIN
    DELETE FROM note_segments_fts
    WHERE old.id BETWEEN 1 AND 8796093022207
      AND rowid BETWEEN old.id * 1048576 AND old.id * 1048576 + 1048575;
    INSERT INTO note_segments_fts(rowid, text, speaker)
    SELECT new.id * 1048576 + segment.key, json_extract(segment.value, '$.text'), CASE WHEN json_type(segment.value, '$.speakerName') = 'text' AND trim(json_extract(segment.value, '$.speakerName')) != '' AND COALESCE(json_type(segment.value, '$.speakerIsPlaceholder'), 'false') != 'true' THEN substr(json_extract(segment.value, '$.speakerName'), 1, 256) WHEN json_type(segment.value, '$.speaker') = 'text' THEN (SELECT substr(display_name, 1, 256) FROM speaker_mappings WHERE note_id = new.id AND speaker_id = json_extract(segment.value, '$.speaker')) END
    FROM json_each(CASE WHEN json_valid(new.transcript) THEN CASE WHEN json_type(new.transcript) = 'array' THEN new.transcript END END) AS segment
    WHERE segment.type = 'object' AND json_type(segment.value, '$.text') = 'text'
      AND segment.key < 1048576 AND new.id BETWEEN 1 AND 8796093022207;
END;

CREATE TRIGGER note_segments_fts_delete AFTER DELETE ON notes BEGIN
    DELETE FROM note_segments_fts
    WHERE old.id BETWEEN 1 AND 8796093022207
      AND rowid BETWEEN old.id * 1048576 AND old.id * 1048576 + 1048575;
END;

CREATE TRIGGER note_segments_fts_speaker_insert AFTER INSERT ON speaker_mappings BEGIN
    DELETE FROM note_segments_fts
    WHERE new.note_id BETWEEN 1 AND 8796093022207
      AND rowid BETWEEN new.note_id * 1048576 AND new.note_id * 1048576 + 1048575;
    INSERT INTO note_segments_fts(rowid, text, speaker)
    SELECT notes.id * 1048576 + segment.key, json_extract(segment.value, '$.text'), CASE WHEN json_type(segment.value, '$.speakerName') = 'text' AND trim(json_extract(segment.value, '$.speakerName')) != '' AND COALESCE(json_type(segment.value, '$.speakerIsPlaceholder'), 'false') != 'true' THEN substr(json_extract(segment.value, '$.speakerName'), 1, 256) WHEN json_type(segment.value, '$.speaker') = 'text' THEN (SELECT substr(display_name, 1, 256) FROM speaker_mappings WHERE note_id = notes.id AND speaker_id = json_extract(segment.value, '$.speaker')) END
    FROM notes, json_each(CASE WHEN json_valid(notes.transcript) THEN CASE WHEN json_type(notes.transcript) = 'array' THEN notes.transcript END END) AS segment
    WHERE segment.type = 'object' AND json_type(segment.value, '$.text') = 'text'
      AND segment.key < 1048576 AND notes.id BETWEEN 1 AND 8796093022207 AND notes.id = new.note_id;
END;

-- Only the key and the name: a profile link or an origin change names nobody.
CREATE TRIGGER note_segments_fts_speaker_update AFTER UPDATE OF note_id, speaker_id, display_name ON speaker_mappings BEGIN
    DELETE FROM note_segments_fts
    WHERE old.note_id BETWEEN 1 AND 8796093022207
      AND rowid BETWEEN old.note_id * 1048576 AND old.note_id * 1048576 + 1048575;
    DELETE FROM note_segments_fts
    WHERE new.note_id BETWEEN 1 AND 8796093022207
      AND rowid BETWEEN new.note_id * 1048576 AND new.note_id * 1048576 + 1048575;
    INSERT INTO note_segments_fts(rowid, text, speaker)
    SELECT notes.id * 1048576 + segment.key, json_extract(segment.value, '$.text'), CASE WHEN json_type(segment.value, '$.speakerName') = 'text' AND trim(json_extract(segment.value, '$.speakerName')) != '' AND COALESCE(json_type(segment.value, '$.speakerIsPlaceholder'), 'false') != 'true' THEN substr(json_extract(segment.value, '$.speakerName'), 1, 256) WHEN json_type(segment.value, '$.speaker') = 'text' THEN (SELECT substr(display_name, 1, 256) FROM speaker_mappings WHERE note_id = notes.id AND speaker_id = json_extract(segment.value, '$.speaker')) END
    FROM notes, json_each(CASE WHEN json_valid(notes.transcript) THEN CASE WHEN json_type(notes.transcript) = 'array' THEN notes.transcript END END) AS segment
    WHERE segment.type = 'object' AND json_type(segment.value, '$.text') = 'text'
      AND segment.key < 1048576 AND notes.id BETWEEN 1 AND 8796093022207 AND notes.id IN (old.note_id, new.note_id);
END;

-- Deleting a note deletes its mappings too; its rows are already gone and
-- there is no note left to re-index.
CREATE TRIGGER note_segments_fts_speaker_delete AFTER DELETE ON speaker_mappings BEGIN
    DELETE FROM note_segments_fts
    WHERE old.note_id BETWEEN 1 AND 8796093022207
      AND rowid BETWEEN old.note_id * 1048576 AND old.note_id * 1048576 + 1048575;
    INSERT INTO note_segments_fts(rowid, text, speaker)
    SELECT notes.id * 1048576 + segment.key, json_extract(segment.value, '$.text'), CASE WHEN json_type(segment.value, '$.speakerName') = 'text' AND trim(json_extract(segment.value, '$.speakerName')) != '' AND COALESCE(json_type(segment.value, '$.speakerIsPlaceholder'), 'false') != 'true' THEN substr(json_extract(segment.value, '$.speakerName'), 1, 256) WHEN json_type(segment.value, '$.speaker') = 'text' THEN (SELECT substr(display_name, 1, 256) FROM speaker_mappings WHERE note_id = notes.id AND speaker_id = json_extract(segment.value, '$.speaker')) END
    FROM notes, json_each(CASE WHEN json_valid(notes.transcript) THEN CASE WHEN json_type(notes.transcript) = 'array' THEN notes.transcript END END) AS segment
    WHERE segment.type = 'object' AND json_type(segment.value, '$.text') = 'text'
      AND segment.key < 1048576 AND notes.id BETWEEN 1 AND 8796093022207 AND notes.id = old.note_id;
END;
