-- Retry incomplete summaries with participant context using the user-message prompt.
UPDATE note_summary_jobs
SET chunks_json = '{}', completed = 0
WHERE trim(source_participants) NOT IN ('', '[]') AND chunks_json <> '{}'
  AND status IN ('queued', 'processing', 'failed', 'interrupted', 'cancelled');
