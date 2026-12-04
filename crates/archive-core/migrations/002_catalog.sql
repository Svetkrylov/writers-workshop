CREATE TABLE subcategories (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('character', 'organization', 'country', 'place', 'event', 'lore')),
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,
    UNIQUE (kind, name_key)
);

ALTER TABLE records ADD COLUMN subcategory_id TEXT REFERENCES subcategories(id);

CREATE TABLE project_tags (
    name_key TEXT PRIMARY KEY,
    name TEXT NOT NULL
);
