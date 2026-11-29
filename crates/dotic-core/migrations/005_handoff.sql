ALTER TABLE tasks ADD COLUMN handoff_at TEXT;
ALTER TABLE tasks ADD COLUMN handoff_launcher_id INTEGER;
ALTER TABLE tasks ADD COLUMN handoff_state TEXT NOT NULL DEFAULT 'none';
ALTER TABLE tasks ADD COLUMN handed_off_at TEXT;

ALTER TABLE checks ADD COLUMN stopped_reason TEXT;
ALTER TABLE checks ADD COLUMN run_requested INTEGER NOT NULL DEFAULT 0;

CREATE TABLE launchers (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    name         TEXT NOT NULL UNIQUE,
    command      TEXT NOT NULL,
    working_dir  TEXT,
    timeout_secs INTEGER NOT NULL DEFAULT 1800,
    is_default   INTEGER NOT NULL DEFAULT 0,
    enabled      INTEGER NOT NULL DEFAULT 0,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL
);

CREATE TABLE launch_runs (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id       INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    launcher_id   INTEGER REFERENCES launchers(id) ON DELETE SET NULL,
    launcher_name TEXT NOT NULL,
    command       TEXT NOT NULL,
    trigger       TEXT NOT NULL,
    started_at    TEXT NOT NULL,
    ended_at      TEXT,
    output        TEXT,
    interrupted   INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_launch_runs_task ON launch_runs(task_id);

INSERT INTO launchers (name, command, timeout_secs, is_default, enabled, created_at, updated_at) VALUES
 ('read-only',
  'claude -p "Work on AuTo-DoTic task #{id}: claim it, follow its notes, comment what you did, then complete it." --allowedTools "Read,Grep,Glob,mcp__auto-dotic"',
  1800, 0, 0, '2026-11-29T00:00:00Z', '2026-11-29T00:00:00Z'),
 ('git + gh',
  'claude -p "Work on AuTo-DoTic task #{id}: claim it, follow its notes, comment what you did, then complete it." --allowedTools "Read,Edit,Grep,Glob,Bash(git:*),Bash(gh:*),mcp__auto-dotic"',
  1800, 0, 0, '2026-11-29T00:00:00Z', '2026-11-29T00:00:00Z');
