CREATE TABLE project (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    sample INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE sources (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    paragraph_count INTEGER NOT NULL
);

CREATE TABLE records (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('character', 'organization', 'country', 'place', 'event', 'lore')),
    title TEXT NOT NULL,
    summary TEXT NOT NULL,
    aliases TEXT NOT NULL,
    tags TEXT NOT NULL,
    properties TEXT NOT NULL,
    timing TEXT NOT NULL,
    source_id TEXT REFERENCES sources(id),
    source_paragraph INTEGER,
    archived INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE relations (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES records(id),
    target_id TEXT NOT NULL REFERENCES records(id),
    label TEXT NOT NULL,
    directed INTEGER NOT NULL,
    start_event_id TEXT REFERENCES records(id),
    end_event_id TEXT REFERENCES records(id),
    end_unknown INTEGER NOT NULL,
    CHECK (source_id <> target_id)
);

CREATE VIRTUAL TABLE record_search USING fts5(
    record_id UNINDEXED,
    content,
    tokenize = 'unicode61 remove_diacritics 0'
);

CREATE TABLE revisions (
    id INTEGER PRIMARY KEY,
    subject_type TEXT NOT NULL,
    subject_id TEXT NOT NULL,
    previous TEXT,
    current TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
