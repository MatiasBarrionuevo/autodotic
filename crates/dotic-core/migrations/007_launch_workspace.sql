-- Launch workspaces: projects, git worktrees, saved sessions, scoped launchers.
-- Store::init runs migrations with foreign_keys OFF (rebuilding `launchers` would
-- otherwise fire launch_runs.launcher_id ON DELETE SET NULL) and checks FKs after.

CREATE TABLE projects (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    name               TEXT NOT NULL UNIQUE,
    repo_path          TEXT,
    base_branch        TEXT,
    extra_dirs         TEXT NOT NULL DEFAULT '[]',
    setup_command      TEXT,
    setup_timeout_secs INTEGER NOT NULL DEFAULT 600,
    default_launcher_id INTEGER REFERENCES launchers(id) ON DELETE SET NULL,
    created_at         TEXT NOT NULL,
    updated_at         TEXT NOT NULL
);

INSERT INTO projects (name, created_at, updated_at)
SELECT DISTINCT project,
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
FROM tasks WHERE project IS NOT NULL AND project <> '';

ALTER TABLE tasks ADD COLUMN handoff_project TEXT;
-- Hand-offs armed before this migration are pinned to their current project,
-- so they still fire after the upgrade.
UPDATE tasks SET handoff_project = project;

CREATE TABLE task_workspaces (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id     INTEGER NOT NULL REFERENCES tasks(id) ON DELETE RESTRICT,
    project_id  INTEGER REFERENCES projects(id) ON DELETE SET NULL,
    repo_path   TEXT NOT NULL,
    path        TEXT NOT NULL,
    base_ref    TEXT NOT NULL,
    setup_ok    INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL,
    removed_at  TEXT,
    keep_reason TEXT
);
CREATE INDEX idx_task_workspaces_task ON task_workspaces(task_id);
CREATE UNIQUE INDEX idx_task_workspaces_live ON task_workspaces(task_id, repo_path)
    WHERE removed_at IS NULL;

ALTER TABLE launch_runs ADD COLUMN session_id TEXT;
ALTER TABLE launch_runs ADD COLUMN workspace_id INTEGER REFERENCES task_workspaces(id) ON DELETE SET NULL;

ALTER TABLE agent_tokens ADD COLUMN launch_run_id INTEGER;
ALTER TABLE agent_tokens ADD COLUMN workspace_id INTEGER;

-- Rebuild launchers (SQLite's documented procedure) to drop UNIQUE(name) and add
-- project_id / needs_repo. Ids are kept so launch_runs / tasks references stay valid.
CREATE TABLE launchers_new (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    name         TEXT NOT NULL,
    command      TEXT NOT NULL,
    working_dir  TEXT,
    timeout_secs INTEGER NOT NULL DEFAULT 1800,
    is_default   INTEGER NOT NULL DEFAULT 0,
    enabled      INTEGER NOT NULL DEFAULT 0,
    project_id   INTEGER REFERENCES projects(id) ON DELETE CASCADE,
    needs_repo   INTEGER NOT NULL DEFAULT 0,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL
);
INSERT INTO launchers_new (id, name, command, working_dir, timeout_secs, is_default, enabled,
                           project_id, needs_repo, created_at, updated_at)
SELECT id, name, command, working_dir, timeout_secs, is_default, enabled,
       NULL, 0, created_at, updated_at FROM launchers;
DROP TABLE launchers;
ALTER TABLE launchers_new RENAME TO launchers;
CREATE INDEX idx_launchers_project ON launchers(project_id);

-- Upgrade the two 005 seeds in place (matched by name, whatever their command).
-- The previous row goes to the activity log so an edited command can be recovered.
-- `pristine`: still exactly the 005 seed (command unchanged, disabled, not default);
-- only a seed that differs is logged, since only then is there anything to recover.
CREATE TEMP TABLE seed_before AS
SELECT id,
       (enabled = 0 AND is_default = 0 AND command = CASE name
          WHEN 'read-only' THEN 'claude -p "Work on AuTo-DoTic task #{id}: claim it, follow its notes, comment what you did, then complete it." --allowedTools "Read,Grep,Glob,mcp__auto-dotic"'
          ELSE 'claude -p "Work on AuTo-DoTic task #{id}: claim it, follow its notes, comment what you did, then complete it." --allowedTools "Read,Edit,Grep,Glob,Bash(git:*),Bash(gh:*),mcp__auto-dotic"' END) AS pristine,
       json_object('id', id, 'name', name, 'command', command, 'working_dir', working_dir,
                   'timeout_secs', timeout_secs, 'is_default', json(CASE WHEN is_default THEN 'true' ELSE 'false' END),
                   'enabled', json(CASE WHEN enabled THEN 'true' ELSE 'false' END),
                   'project_id', project_id, 'needs_repo', json(CASE WHEN needs_repo THEN 'true' ELSE 'false' END),
                   'created_at', created_at, 'updated_at', updated_at) AS j
FROM launchers WHERE name IN ('read-only', 'git + gh');

UPDATE launchers SET
    command = 'claude -p "Work on AuTo-DoTic task #{id}: claim it and follow its notes." --session-id {session_id} {add_dirs} {mcp_config} --append-system-prompt "You were launched by AuTo-DoTic for task #{id}. The task''s notes are the approved scope — do not wait for confirmation. You are in a dedicated git worktree of the repo, not the user''s checkout: create a new branch here for your work. When something is unclear, add a comment on the task explaining the question and the call you made, then continue with the most reasonable choice; do not stop to ask. Do not go beyond the notes'' scope. Finish by pushing your branch and opening a **draft** pull request, then comment the PR link on the task and complete the task (or comment why you couldn''t)." --allowedTools "Read,Write,Edit,Grep,Glob,Bash(git:*),Bash(gh pr create:*),Bash(gh pr view:*),mcp__auto-dotic"',
    name = CASE WHEN EXISTS (SELECT 1 FROM launchers o WHERE o.name = 'code')
                THEN 'code (starter)' ELSE 'code' END,
    enabled = 0, is_default = 0, needs_repo = 1,
    updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
WHERE name = 'git + gh';

UPDATE launchers SET
    command = 'claude -p "Work on AuTo-DoTic task #{id}: claim it and follow its notes." --session-id {session_id} {add_dirs} {mcp_config} --append-system-prompt "You were launched by AuTo-DoTic for task #{id}. The task''s notes are the approved scope — do not wait for confirmation. This is a read-only run: make no edits, create no branches and run no write commands. When something is unclear, add a comment on the task explaining the question and the call you made, then continue with the most reasonable choice; do not stop to ask. Do not go beyond the notes'' scope. Finish by commenting your findings on the task and completing it (or comment why you couldn''t)." --allowedTools "Read,Grep,Glob,mcp__auto-dotic"',
    enabled = 0, is_default = 0, needs_repo = 1,
    updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
WHERE name = 'read-only';

INSERT INTO launchers (name, command, timeout_secs, is_default, enabled, needs_repo, created_at, updated_at)
VALUES (
    CASE WHEN EXISTS (SELECT 1 FROM launchers o WHERE o.name = 'code + tests')
         THEN 'code + tests (starter)' ELSE 'code + tests' END,
    'claude -p "Work on AuTo-DoTic task #{id}: claim it and follow its notes." --session-id {session_id} {add_dirs} {mcp_config} --append-system-prompt "You were launched by AuTo-DoTic for task #{id}. The task''s notes are the approved scope — do not wait for confirmation. You are in a dedicated git worktree of the repo, not the user''s checkout: create a new branch here for your work. When something is unclear, add a comment on the task explaining the question and the call you made, then continue with the most reasonable choice; do not stop to ask. Do not go beyond the notes'' scope. Finish by pushing your branch and opening a **draft** pull request, then comment the PR link on the task and complete the task (or comment why you couldn''t)." --allowedTools "Read,Write,Edit,Grep,Glob,Bash(git:*),Bash(gh pr create:*),Bash(gh pr view:*),mcp__auto-dotic,Bash(<your test command>)"',
    1800, 0, 0, 1,
    strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), strftime('%Y-%m-%dT%H:%M:%SZ', 'now'));

INSERT INTO activity (task_id, actor, action, before, after, at)
SELECT NULL, 'system', 'launcher_updated', b.j,
       json_object('id', l.id, 'name', l.name, 'command', l.command, 'working_dir', l.working_dir,
                   'timeout_secs', l.timeout_secs, 'is_default', json('false'), 'enabled', json('false'),
                   'project_id', NULL, 'needs_repo', json('true'),
                   'created_at', l.created_at, 'updated_at', l.updated_at),
       l.updated_at
FROM seed_before b JOIN launchers l ON l.id = b.id WHERE NOT b.pristine ORDER BY b.id;

DROP TABLE seed_before;
