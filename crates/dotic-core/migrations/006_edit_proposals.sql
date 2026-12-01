CREATE TABLE edit_proposals (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id     INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  agent       TEXT NOT NULL,
  changes     TEXT NOT NULL,   -- JSON: { field: { base, value } }
  base_snapshot TEXT NOT NULL, -- JSON: all proposable fields at open/rebase
  notified    INTEGER NOT NULL DEFAULT 0,
  version     INTEGER NOT NULL DEFAULT 1,
  state       TEXT NOT NULL,   -- open | approved | rejected | withdrawn
  reason      TEXT,            -- e.g. task_cancelled
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL,
  decided_at  TEXT
);
CREATE UNIQUE INDEX idx_proposals_open ON edit_proposals(task_id, agent) WHERE state = 'open';
