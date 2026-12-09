# Test a check while editing it, and lowercase tickets in branches (2026-12-04)

Two small changes, brainstormed together. Size: small; short design.

## 1. Test a check while editing it

**Why.** Run now only works on a saved, approved check, runs the saved
definition (not the form), refuses pending checks, and is a real run: it is
recorded and can notify, hand off or complete the task. So Matias can't try
an agent's proposed command before approving it, or try his own edits before
saving.

**Goal.** A **Test** button that runs exactly what is in the form, unsaved,
and shows what would happen, with no side effects.

**Non-goals.** Recording tests in run history or Activity; testing the
launcher of a hand-off check (a test never launches anything).

**Anti-goals.** A test that changes anything: no `check_runs` row, no
`last_match` update, no notification, no hand-off, no completion, no change
to `next_run_at`.

**Approaches considered.**
- **New "test definition" command (picked).** The UI sends the form's
  `CheckDef`; the app runs it through the same `runner.run` and the same
  condition evaluation the scheduler uses and returns the result. No store
  access.
- Save a draft, then Run now: rejected; saving approves the check, and Run
  now records the run and can hand off or complete.
- UI-only: impossible; the UI can't run commands.

**Design.**
- Core: a pure function (e.g. `test_check(runner, def) -> TestOutcome`) that
  validates the def the way saving does (Matias-facing errors for a bad regex
  or schedule-independent fields), runs the command with the def's working
  dir and timeout, and returns: exit code (or timeout/spawn error), stdout and
  stderr (same truncation as real runs), duration, a matched flag per
  condition, and the overall match under the def's combinator. The schedule is
  ignored.
- Tauri command `test_check(task_id, def)`: human only (the UI is the only
  caller; no MCP tool). `task_id` is only for authorization/context; the def
  is what runs.
- UI, `CheckEditor`: **Test** button beside Save, built from the current form
  (same `build()` validation; its error shows instead of running). While it
  runs the button reads "Testing…" and is disabled. The result panel shows
  exit code, duration, output, ✓/✗ per condition, and "Would match" /
  "Wouldn't match". If the form is edited after a test, the panel is marked
  out of date.
- UI, read-only pending-check summary (`CheckDetails` with Approve, in
  Approvals and on the task page): **Test** next to Approve, running the
  check's stored def.
- Commandless checks (plain reminder, hand off when unblocked): Test is
  disabled with a short reason.
- Hidden characters: if the command has hidden characters (existing
  `hasHiddenChars`), Test asks for confirmation first, since it runs the
  command as shown.

**Left to the builder.** Result panel layout and styling; exact shape of
`TestOutcome`; whether per-condition results come from a new helper beside
`evaluate` (the overall result must stay identical to `evaluate`).

## 2. Lowercase ticket in branch names

**Why.** Matias wants generated branch names all lowercase:
`mbarrionuevo/pds-1_fix-login-error`, not `mbarrionuevo/PDS-1_fix-login-error`.

**Decisions (Matias, 2026-12-04).**
- The ticket field itself stays upper-case (`PDS-1`); only its use in branch
  names is lowercased.
- Generated branches use the lowercase ticket.
- Written (typed) branches accept the ticket prefix in either case
  (`PDS-1_` or `pds-1_`), so existing branches keep working.
- Because macOS's filesystem is case-insensitive, two live branches that
  differ only in case count as the same branch: the one-task-per-branch check
  and the generated-name collision check (`free_generated`) compare
  case-insensitively.

**Design.**
- `branch::generate` lowercases the ticket.
- `branch::check_pattern` accepts the ticket prefix case-insensitively (with
  a task ticket: that ticket in either case; without: `[A-Za-z][A-Za-z0-9]*-[0-9]+`
  — any mixed case allowed is acceptable, the builder may restrict it to all
  upper or all lower). Its error example shows the lowercase form.
- `fields::ticket_part` / `stale_generated` treat the ticket part
  case-insensitively for written branches, but a **generated** branch whose
  ticket part is upper-case counts as stale, so unlocked generated branches
  are regenerated in lowercase on their next `ensure_branch` (task edit or
  hand-off). Branches locked by a live workspace are left alone.
- Case-insensitive holder checks: `db::branch_holder` and
  `wdb::branch_recorded_for_other` compare with `COLLATE NOCASE` (or
  `lower()`); check the partial unique index on live branches still does what
  it should (it is case-sensitive; the app-level check is the guard).
- Mirror in `ui/src/branch.ts` (Settings example becomes lowercase).
- Text: MCP tool descriptions and starter prompts that say
  `{owner}/{TICKET}_{slug}` change to `{owner}/{ticket}_{slug}` with a note
  that the ticket is lowercased; README convention text likewise. Starter
  prompt changes follow the usual "migration rewrites starters unchanged from
  the last version" rule only if the starter text mentions the form.

**Left to the builder.** Whether the regeneration happens lazily (as above)
or with a one-off migration — lazy is the call unless it proves awkward.
