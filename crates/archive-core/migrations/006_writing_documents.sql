CREATE TABLE writing_documents (
    id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN ('manuscript', 'note')),
    title TEXT NOT NULL,
    folder TEXT NOT NULL DEFAULT '',
    author TEXT NOT NULL DEFAULT '',
    language TEXT NOT NULL DEFAULT 'ru',
    body TEXT NOT NULL DEFAULT '',
    archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    revision INTEGER NOT NULL DEFAULT 1,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);

CREATE VIRTUAL TABLE writing_search USING fts5(
    title, folder, body, content='writing_documents', content_rowid='rowid', tokenize='unicode61'
);

CREATE TRIGGER writing_search_insert AFTER INSERT ON writing_documents BEGIN
    INSERT INTO writing_search(rowid, title, folder, body) VALUES (new.rowid, new.title, new.folder, new.body);
END;

CREATE TRIGGER writing_search_update AFTER UPDATE OF title, folder, body ON writing_documents BEGIN
    INSERT INTO writing_search(writing_search, rowid, title, folder, body)
    VALUES ('delete', old.rowid, old.title, old.folder, old.body);
    INSERT INTO writing_search(rowid, title, folder, body) VALUES (new.rowid, new.title, new.folder, new.body);
END;

CREATE TRIGGER writing_search_delete AFTER DELETE ON writing_documents BEGIN
    INSERT INTO writing_search(writing_search, rowid, title, folder, body)
    VALUES ('delete', old.rowid, old.title, old.folder, old.body);
END;
