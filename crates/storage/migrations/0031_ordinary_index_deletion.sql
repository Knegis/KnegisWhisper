-- KNEG-739, KNEG-750: the option `secure-delete` from 0030 goes off again.
--
-- The bundled SQLite, 3.46.0, misreads it for a word that one row says often,
-- from about 64 times. Writing such a row again left the old entry in the
-- index, and after the note was deleted every search for that word failed. The
-- option also made each edit of a note and each name for a speaker many times
-- slower.
--
-- `erase::finish` merges the indexes after a permanent deletion instead, or
-- makes them again, so that nothing they only marked as deleted stays.
INSERT INTO notes_fts(notes_fts, rank) VALUES ('secure-delete', 0);
INSERT INTO note_segments_fts(note_segments_fts, rank) VALUES ('secure-delete', 0);
INSERT INTO transcriptions_fts(transcriptions_fts, rank) VALUES ('secure-delete', 0);

-- Without the entries that 0030 has left behind.
INSERT INTO notes_fts(notes_fts) VALUES ('rebuild');
INSERT INTO note_segments_fts(note_segments_fts) VALUES ('rebuild');
INSERT INTO transcriptions_fts(transcriptions_fts) VALUES ('rebuild');
