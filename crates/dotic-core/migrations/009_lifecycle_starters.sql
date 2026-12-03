-- Starter launchers: the draft-PR prompt now says to set the task's pr_url
-- instead of commenting the PR link, so the PR is tracked and the task goes to
-- review. Every launcher whose command is exactly a 007 starter command is
-- updated, enabled and default ones included (R12); an edited command is left
-- alone. The prior row of each updated launcher goes to the activity log, unless
-- the activity log is empty (a fresh install has no history to annotate, and
-- 007 likewise logs nothing for pristine seeds).

CREATE TEMP TABLE had_history AS SELECT EXISTS (SELECT 1 FROM activity) AS h;

CREATE TEMP TABLE starter_before AS
SELECT id,
       json_object('id', id, 'name', name, 'command', command, 'working_dir', working_dir,
                   'timeout_secs', timeout_secs, 'is_default', json(CASE WHEN is_default THEN 'true' ELSE 'false' END),
                   'enabled', json(CASE WHEN enabled THEN 'true' ELSE 'false' END),
                   'project_id', project_id, 'needs_repo', json(CASE WHEN needs_repo THEN 'true' ELSE 'false' END),
                   'created_at', created_at, 'updated_at', updated_at) AS j
FROM launchers
WHERE command IN (
    'claude -p "Work on AuTo-DoTic task #{id}: claim it and follow its notes." --session-id {session_id} {add_dirs} {mcp_config} --append-system-prompt "You were launched by AuTo-DoTic for task #{id}. The task''s notes are the approved scope — do not wait for confirmation. You are in a dedicated git worktree of the repo, not the user''s checkout: create a new branch here for your work. When something is unclear, add a comment on the task explaining the question and the call you made, then continue with the most reasonable choice; do not stop to ask. Do not go beyond the notes'' scope. Finish by pushing your branch and opening a **draft** pull request, then comment the PR link on the task and complete the task (or comment why you couldn''t)." --allowedTools "Read,Write,Edit,Grep,Glob,Bash(git:*),Bash(gh pr create:*),Bash(gh pr view:*),mcp__auto-dotic"',
    'claude -p "Work on AuTo-DoTic task #{id}: claim it and follow its notes." --session-id {session_id} {add_dirs} {mcp_config} --append-system-prompt "You were launched by AuTo-DoTic for task #{id}. The task''s notes are the approved scope — do not wait for confirmation. You are in a dedicated git worktree of the repo, not the user''s checkout: create a new branch here for your work. When something is unclear, add a comment on the task explaining the question and the call you made, then continue with the most reasonable choice; do not stop to ask. Do not go beyond the notes'' scope. Finish by pushing your branch and opening a **draft** pull request, then comment the PR link on the task and complete the task (or comment why you couldn''t)." --allowedTools "Read,Write,Edit,Grep,Glob,Bash(git:*),Bash(gh pr create:*),Bash(gh pr view:*),mcp__auto-dotic,Bash(<your test command>)"');

UPDATE launchers SET
    command = REPLACE(command, 'then comment the PR link on the task and complete the task', 'then set the task''s pr_url with update_task and complete the task'),
    updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
WHERE id IN (SELECT id FROM starter_before);

INSERT INTO activity (task_id, actor, action, before, after, at)
SELECT NULL, 'system', 'launcher_updated', b.j,
       json_object('id', l.id, 'name', l.name, 'command', l.command, 'working_dir', l.working_dir,
                   'timeout_secs', l.timeout_secs, 'is_default', json(CASE WHEN l.is_default THEN 'true' ELSE 'false' END),
                   'enabled', json(CASE WHEN l.enabled THEN 'true' ELSE 'false' END),
                   'project_id', l.project_id, 'needs_repo', json(CASE WHEN l.needs_repo THEN 'true' ELSE 'false' END),
                   'created_at', l.created_at, 'updated_at', l.updated_at),
       l.updated_at
FROM starter_before b JOIN launchers l ON l.id = b.id
WHERE (SELECT h FROM had_history) ORDER BY b.id;

DROP TABLE starter_before;
DROP TABLE had_history;
