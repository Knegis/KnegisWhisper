-- KNEG-73: search by meaning. One vector per transcript row, made by a local
-- embedding model, stored with the model's id and a SHA-256 of the row's text
-- -- never the text itself, so the index adds no copy of a transcript. A row
-- whose text changes is embedded again; a deleted note's vectors go with it.
-- Empty until the person turns search by meaning on and installs the model.
CREATE TABLE note_row_vectors (
    note_id INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    row_index INTEGER NOT NULL,
    model TEXT NOT NULL,
    text_hash TEXT NOT NULL,
    vector BLOB NOT NULL,
    PRIMARY KEY (note_id, row_index)
);
