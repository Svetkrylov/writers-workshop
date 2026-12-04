CREATE TABLE IF NOT EXISTS record_images (
    record_id TEXT PRIMARY KEY REFERENCES records(id) ON DELETE CASCADE,
    image BLOB NOT NULL,
    thumbnail BLOB NOT NULL
);
