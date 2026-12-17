-- Add nullable JSON Schema form column to approvals (ADR 0052 §7).
ALTER TABLE approvals ADD COLUMN form TEXT;
