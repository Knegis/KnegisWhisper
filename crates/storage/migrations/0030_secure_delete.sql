-- KNEG-710: a deleted note or dictation stayed readable in the search indexes.
-- FTS5 marks a deleted entry and keeps its words until it happens to merge
-- that part of the index. With secure-delete it removes them at once. The
-- option is stored in each index, so a migration that makes one again has to
-- set it again.
INSERT INTO notes_fts(notes_fts, rank) VALUES ('secure-delete', 1);
INSERT INTO note_segments_fts(note_segments_fts, rank) VALUES ('secure-delete', 1);
INSERT INTO transcriptions_fts(transcriptions_fts, rank) VALUES ('secure-delete', 1);

-- The option covers deletions from now on. A rebuild drops what earlier ones
-- left. The old index pages are then unused, and `erase::rewrite_once` rewrites
-- the file without them.
INSERT INTO notes_fts(notes_fts) VALUES ('rebuild');
INSERT INTO note_segments_fts(note_segments_fts) VALUES ('rebuild');
INSERT INTO transcriptions_fts(transcriptions_fts) VALUES ('rebuild');
