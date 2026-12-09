-- KNEG-605: a summary names the speakers as they were named when it was made,
-- so their names are part of what it is made from, beside its transcript and
-- its people. Each is the note's speaker_mappings as one JSON object, keyed by
-- speaker label in order. NULL on a summary or job made before this: the names
-- it was made with are unknown, so it is not judged by them.
ALTER TABLE note_summary_jobs ADD COLUMN source_speakers TEXT;
ALTER TABLE note_summary_meta ADD COLUMN source_speakers TEXT;
