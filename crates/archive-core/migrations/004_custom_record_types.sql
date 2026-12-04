CREATE TABLE custom_record_types (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    name_key TEXT NOT NULL UNIQUE,
    base_kind TEXT NOT NULL CHECK (base_kind IN ('character', 'organization', 'country', 'place', 'event', 'lore'))
);

ALTER TABLE records ADD COLUMN custom_type_id TEXT REFERENCES custom_record_types(id);

CREATE TABLE subcategories_v4 (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('character', 'organization', 'country', 'place', 'event', 'lore')),
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,
    custom_type_id TEXT REFERENCES custom_record_types(id)
);

INSERT INTO subcategories_v4 (id,kind,name,name_key)
SELECT id,kind,name,name_key FROM subcategories;
DROP TABLE subcategories;
ALTER TABLE subcategories_v4 RENAME TO subcategories;

CREATE UNIQUE INDEX subcategories_scope_name
ON subcategories (kind, coalesce(custom_type_id, ''), name_key);
