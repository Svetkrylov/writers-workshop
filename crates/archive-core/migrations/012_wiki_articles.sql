CREATE TABLE wiki_articles (
    record_id TEXT PRIMARY KEY REFERENCES records(id) ON DELETE CASCADE,
    data JSON NOT NULL CHECK (json_valid(data))
);
