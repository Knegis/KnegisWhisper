-- A profile without a stored speech service used to send speech to OpenAI if
-- a key was saved, also when that key was saved for summaries. Now nothing is
-- sent until a service is chosen.
--
-- Whoever has used OpenAI that way keeps it, as a stored choice. The proof is
-- text in the history that came back from OpenAI, or a file imported through
-- it. With neither, the app asks once.
--
-- Only dictations made here count: they have the route_kind 'dictation', which
-- OpenWhispr never writes. It also names OpenAI for services that aren't, so
-- history imported from it is no proof.

INSERT INTO settings (key, value, updated_at)
SELECT 'transcription.route',
       '{"transcriptionMode":"providers","cloudTranscriptionProvider":"openai"}',
       CURRENT_TIMESTAMP
WHERE NOT EXISTS (SELECT 1 FROM settings WHERE key = 'transcription.route')
  AND (EXISTS (SELECT 1 FROM transcriptions
                 WHERE provider = 'openai' AND route_kind = 'dictation' AND text <> '')
    OR EXISTS (SELECT 1 FROM import_jobs WHERE provider = 'openai' AND stage = 'succeeded'));

-- CASE, because SQLite need not test json_valid before the other conditions.
UPDATE settings
SET value = json_set(value, '$.cloudTranscriptionProvider', 'openai'),
    updated_at = CURRENT_TIMESTAMP
WHERE key = 'transcription.route'
  AND (EXISTS (SELECT 1 FROM transcriptions
                 WHERE provider = 'openai' AND route_kind = 'dictation' AND text <> '')
    OR EXISTS (SELECT 1 FROM import_jobs WHERE provider = 'openai' AND stage = 'succeeded'))
  AND CASE
        WHEN NOT json_valid(value) THEN 0
        WHEN json_type(value) <> 'object' THEN 0
        ELSE trim(coalesce(json_extract(value, '$.cloudTranscriptionProvider'), '')) = ''
             AND coalesce(json_extract(value, '$.useLocalWhisper'), 0) = 0
             AND coalesce(json_extract(value, '$.transcriptionMode'), 'providers')
                 NOT IN ('local', 'self-hosted')
      END;
