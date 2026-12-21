-- Physical input remains independent of editable display names.
-- Historical mixed recordings have no verified input.
ALTER TABLE transcripts ADD COLUMN source TEXT;
