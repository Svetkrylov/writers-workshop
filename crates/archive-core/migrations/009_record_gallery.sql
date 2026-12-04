CREATE TABLE record_gallery (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    record_id TEXT NOT NULL REFERENCES records(id) ON DELETE CASCADE,
    image BLOB NOT NULL,
    thumbnail BLOB NOT NULL,
    preview BLOB
);
INSERT INTO record_gallery(record_id, image, thumbnail)
    SELECT record_id, image, thumbnail FROM record_images;
DROP TABLE record_images;
CREATE INDEX record_gallery_order ON record_gallery(record_id, id);
