-- Agent task fields: ticket, branch (with a flag for generated names) and
-- out_of_scope on tasks; the branch a workspace was made on. A branch belongs to
-- one task at a time, cancelled tasks excepted. The starter prompts now say the
-- branch is prepared for the agent and what out_of_scope is for; only a command
-- that is exactly the 009 text is rewritten (an edited one is left alone).

ALTER TABLE tasks ADD ticket TEXT;
ALTER TABLE tasks ADD branch TEXT;
ALTER TABLE tasks ADD branch_generated INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD out_of_scope TEXT NOT NULL DEFAULT '';
CREATE UNIQUE INDEX idx_tasks_branch_live ON tasks(branch)
    WHERE branch IS NOT NULL AND status <> 'cancelled';

ALTER TABLE task_workspaces ADD branch TEXT;

CREATE TEMP TABLE starter_009 AS
SELECT id FROM launchers
WHERE command IN (
    'claude -p "Work on AuTo-DoTic task #{id}: claim it and follow its notes." --session-id {session_id} {add_dirs} {mcp_config} --append-system-prompt "You were launched by AuTo-DoTic for task #{id}. The task''s notes are the approved scope — do not wait for confirmation. You are in a dedicated git worktree of the repo, not the user''s checkout: create a new branch here for your work. When something is unclear, add a comment on the task explaining the question and the call you made, then continue with the most reasonable choice; do not stop to ask. Do not go beyond the notes'' scope. Finish by pushing your branch and opening a **draft** pull request, then set the task''s pr_url with update_task and complete the task (or comment why you couldn''t)." --allowedTools "Read,Write,Edit,Grep,Glob,Bash(git:*),Bash(gh pr create:*),Bash(gh pr view:*),mcp__auto-dotic"',
    'claude -p "Work on AuTo-DoTic task #{id}: claim it and follow its notes." --session-id {session_id} {add_dirs} {mcp_config} --append-system-prompt "You were launched by AuTo-DoTic for task #{id}. The task''s notes are the approved scope — do not wait for confirmation. You are in a dedicated git worktree of the repo, not the user''s checkout: create a new branch here for your work. When something is unclear, add a comment on the task explaining the question and the call you made, then continue with the most reasonable choice; do not stop to ask. Do not go beyond the notes'' scope. Finish by pushing your branch and opening a **draft** pull request, then set the task''s pr_url with update_task and complete the task (or comment why you couldn''t)." --allowedTools "Read,Write,Edit,Grep,Glob,Bash(git:*),Bash(gh pr create:*),Bash(gh pr view:*),mcp__auto-dotic,Bash(<your test command>)"');

UPDATE launchers SET
    command = REPLACE(command, 'create a new branch here for your work.', 'you are on the task''s branch (see branch in get_task); commit there and push that branch. Do not create or switch branches.'),
    updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
WHERE id IN (SELECT id FROM starter_009);

UPDATE launchers SET
    command = REPLACE(command, 'When something is unclear', 'The task''s out_of_scope lists what not to touch: comment on the task instead of doing it. When something is unclear')
WHERE id IN (SELECT id FROM starter_009);

DROP TABLE starter_009;
