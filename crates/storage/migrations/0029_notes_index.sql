-- Only rebuild the transcript projection when its source changes. Keep
-- the original combined index so cross-field MATCH queries stay identical.
DROP TRIGGER notes_fts_update;
CREATE TRIGGER notes_fts_update AFTER UPDATE OF id, transcript ON notes
WHEN old.id IS NOT new.id OR old.transcript IS NOT new.transcript BEGIN
    DELETE FROM notes_fts WHERE rowid = old.id;
    INSERT INTO notes_fts(rowid, title, content, enhanced_content, transcript_text)
    VALUES (new.id, new.title, new.content, new.enhanced_content, CASE WHEN json_valid(new.transcript) THEN CASE WHEN json_type(new.transcript) = 'array' THEN COALESCE((SELECT group_concat(json_extract(value, '$.text'), char(10)) FROM json_each(new.transcript) WHERE type = 'object' AND json_type(value, '$.text') = 'text'), '') ELSE new.transcript END ELSE COALESCE(new.transcript, '') END);
END;
-- Keep this AFTER UPDATE with a WHEN guard. Restricting both triggers
-- with UPDATE OF left a dangling folder reference in the BEFORE INSERT
-- deletion race on bundled SQLite. The WHEN guard still skips index writes
-- for metadata changes. See a_folder_deleted_between_the_lookup_and_the_save.
CREATE TRIGGER notes_fts_edit AFTER UPDATE ON notes
WHEN (old.title IS NOT new.title OR old.content IS NOT new.content
      OR old.enhanced_content IS NOT new.enhanced_content)
     AND old.id IS new.id AND old.transcript IS new.transcript BEGIN
    UPDATE notes_fts SET title=new.title, content=new.content,
        enhanced_content=new.enhanced_content WHERE rowid=new.id;
END;
