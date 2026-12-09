CREATE TABLE tasks (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    title        TEXT NOT NULL,
    notes        TEXT NOT NULL DEFAULT '',
    status       TEXT NOT NULL,
    agent_policy TEXT NOT NULL,
    due_at       TEXT,
    remind_at    TEXT,
    project      TEXT,
    tags         TEXT NOT NULL DEFAULT '[]',
    created_by   TEXT NOT NULL,
    source       TEXT,
    claim_agent  TEXT,
    claimed_at   TEXT,
    lease_expires_at TEXT,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL
);
CREATE INDEX idx_tasks_status ON tasks(status);

CREATE TABLE comments (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id    INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    author     TEXT NOT NULL,
    text       TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_comments_task ON comments(task_id);

-- Append-only; task_id is intentionally not a foreign key so history survives deletion.
CREATE TABLE activity (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id INTEGER,
    actor   TEXT NOT NULL,
    action  TEXT NOT NULL,
    before  TEXT,
    after   TEXT,
    at      TEXT NOT NULL
);
CREATE INDEX idx_activity_task ON activity(task_id);
