-- Existing snapshots need a provider refresh before they may be linked automatically.
ALTER TABLE calendar_events ADD COLUMN owner_response TEXT;
