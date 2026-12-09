-- Task lifecycle: check roles (ready/done), blockers, PR tracking, review flags,
-- notices. Store::init runs migrations with foreign_keys OFF, so rebuilding
-- `checks` keeps check_runs.check_id valid (ids are preserved); FKs are checked after.

CREATE TABLE checks_new (
    id                    INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id               INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    role                  TEXT NOT NULL,
    def                   TEXT NOT NULL,
    approval              TEXT NOT NULL,
    approved_hash         TEXT,
    approved_at           TEXT,
    proposed_by           TEXT NOT NULL,
    paused                INTEGER NOT NULL DEFAULT 0,
    last_match            INTEGER,
    next_run_at           TEXT,
    pending_notified_hash TEXT,
    stopped_reason        TEXT,
    run_requested         INTEGER NOT NULL DEFAULT 0
);
INSERT INTO checks_new (id, task_id, role, def, approval, approved_hash, approved_at, proposed_by,
                        paused, last_match, next_run_at, pending_notified_hash, stopped_reason,
                        run_requested)
SELECT id, task_id,
       CASE WHEN json_extract(def, '$.notify_mode') = 'on_match_handoff' THEN 'ready' ELSE 'done' END,
       def, approval, approved_hash, approved_at, proposed_by, paused, last_match, next_run_at,
       pending_notified_hash, stopped_reason, run_requested
FROM checks;
DROP TABLE checks;
ALTER TABLE checks_new RENAME TO checks;
CREATE UNIQUE INDEX idx_checks_task_role ON checks(task_id, role);

ALTER TABLE tasks ADD COLUMN pr_url TEXT;
ALTER TABLE tasks ADD COLUMN review_required INTEGER NOT NULL DEFAULT 0;
-- When and by whom pr_url was last set: an agent-linked PR merged before
-- the link doesn't complete the task on its own.
ALTER TABLE tasks ADD COLUMN pr_linked_at TEXT;
ALTER TABLE tasks ADD COLUMN pr_linked_by TEXT;

ALTER TABLE projects ADD COLUMN review_agent_work INTEGER NOT NULL DEFAULT 0;
UPDATE projects SET review_agent_work = 1 WHERE repo_path IS NOT NULL;

CREATE TABLE task_blockers (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id         INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    kind            TEXT NOT NULL,
    blocker_task_id INTEGER REFERENCES tasks(id),
    pr_url          TEXT,
    added_by        TEXT NOT NULL,
    added_at        TEXT NOT NULL,
    UNIQUE(task_id, blocker_task_id),
    UNIQUE(task_id, pr_url)
);
CREATE INDEX idx_task_blockers_blocker ON task_blockers(blocker_task_id);
CREATE INDEX idx_task_blockers_pr ON task_blockers(pr_url);

CREATE TABLE pull_requests (
    pr_url           TEXT PRIMARY KEY,
    state            TEXT NOT NULL,
    is_draft         INTEGER,
    merged_at        TEXT,
    last_checked_at  TEXT,
    last_error       TEXT,
    error_notified   INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE lifecycle_notices (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id    INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    body       TEXT NOT NULL,
    created_at TEXT NOT NULL
);
