-- Schema 20: questions an approval asks (ADR 0047), a JSON array of `Question`, so an
-- answer can be checked against them. NULL for an approval without questions.

ALTER TABLE approvals ADD COLUMN questions TEXT;
