ALTER TABLE lifecycle_notices ADD COLUMN kind TEXT NOT NULL DEFAULT 'pr_needs_look';
CREATE TABLE notifications (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id    INTEGER REFERENCES tasks(id) ON DELETE CASCADE,
    kind       TEXT NOT NULL,
    level      TEXT NOT NULL,
    title      TEXT NOT NULL,
    body       TEXT NOT NULL,
    created_at TEXT NOT NULL,
    seen_at    TEXT
);
CREATE INDEX notifications_created ON notifications(created_at);
CREATE INDEX notifications_unseen ON notifications(id) WHERE seen_at IS NULL;
