-- Bookkeeping so due-date and approval notifications fire once.
-- The due_at value last notified for (a changed due date notifies again).
ALTER TABLE tasks ADD COLUMN due_notified_for TEXT;
-- The definition hash last announced as needing approval.
ALTER TABLE checks ADD COLUMN pending_notified_hash TEXT;
