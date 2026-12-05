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

-- The index's generation. Turning search by meaning off or removing it moves
-- the generation on, and a batch of vectors is stored only under the
-- generation it was started in, so a batch still in flight when the index was
-- cleared cannot fill it again.
CREATE TABLE semantic_index (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    generation INTEGER NOT NULL
);
INSERT INTO semantic_index (id, generation) VALUES (1, 0);
