ALTER TABLE relations ADD COLUMN evidence_source_id TEXT REFERENCES sources(id);
ALTER TABLE relations ADD COLUMN evidence_paragraph INTEGER;
