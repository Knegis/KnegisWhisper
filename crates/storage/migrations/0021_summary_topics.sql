-- KNEG-449: a summary can name the transcript's sections by topic. Each topic
-- is a title and the row where it starts, resolved from the model's source ID
-- as references_json resolves its citations. Empty for a summary made before
-- this, or by a model that gave no topics; the transcript column then keeps
-- its time blocks. Not carried in shared-folder packages: a recipient sees time
-- blocks.
ALTER TABLE note_summary_meta ADD COLUMN topics_json TEXT NOT NULL DEFAULT '[]';
