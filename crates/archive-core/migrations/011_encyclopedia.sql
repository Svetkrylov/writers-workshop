CREATE TABLE world_periods (
  relation_id TEXT PRIMARY KEY REFERENCES relations(id) ON DELETE CASCADE,
  data TEXT NOT NULL CHECK(json_valid(data))
);
CREATE TABLE comic_pages (
  source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
  page INTEGER NOT NULL CHECK(page > 0),
  first_paragraph INTEGER NOT NULL CHECK(first_paragraph > 0),
  regions TEXT NOT NULL CHECK(json_valid(regions)),
  picture BLOB NOT NULL,
  PRIMARY KEY(source_id,page)
);
CREATE TABLE world_reviews (
  record_id TEXT NOT NULL REFERENCES records(id) ON DELETE CASCADE,
  issue TEXT NOT NULL,
  decision TEXT NOT NULL,
  PRIMARY KEY(record_id,issue)
);
