CREATE TABLE record_facts (
    id INTEGER PRIMARY KEY,
    record_id TEXT NOT NULL REFERENCES records(id) ON DELETE CASCADE,
    source_id TEXT NOT NULL REFERENCES sources(id),
    data TEXT NOT NULL CHECK (json_valid(data)),
    UNIQUE (record_id, source_id, data)
);
