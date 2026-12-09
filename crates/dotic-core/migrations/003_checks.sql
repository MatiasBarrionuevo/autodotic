CREATE TABLE checks (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id       INTEGER NOT NULL UNIQUE REFERENCES tasks(id) ON DELETE CASCADE,
    def           TEXT NOT NULL,
    approval      TEXT NOT NULL,
    approved_hash TEXT,
    approved_at   TEXT,
    proposed_by   TEXT NOT NULL,
    paused        INTEGER NOT NULL DEFAULT 0,
    last_match    INTEGER,
    next_run_at   TEXT
);

CREATE TABLE check_runs (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    check_id   INTEGER NOT NULL REFERENCES checks(id) ON DELETE CASCADE,
    started_at TEXT NOT NULL,
    ended_at   TEXT NOT NULL,
    output     TEXT NOT NULL,
    matched    INTEGER NOT NULL,
    notified   INTEGER NOT NULL
);
CREATE INDEX idx_check_runs_check ON check_runs(check_id);
