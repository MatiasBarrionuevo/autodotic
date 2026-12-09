# Task search by title or #id — design

**Status:** proposed, 2026-12-01 · **Size:** small change (desktop UI only)

## Why
Agents refer to tasks as "task {id}" or by part of the title. Today the app shows no IDs and has no search, so there's no quick way to find the task an agent means — often one that is already Done.

## Goals
- Find any task (any status) by `#id` or part of its title, from the desktop app.
- Show each task's ID in the list rows and in the task detail.

## Non-goals
- MCP/agent-side search, backend or schema changes.
- Searching notes, comments or other fields; fuzzy/typo-tolerant matching.

## Approaches
- **A. Search box above the list, across all tasks** — picked.
- **B. Box that filters only the current view** — rejected: misses Done/Cancelled tasks, which is the main case.
- **C. Quick-jump popup (Cmd/Ctrl+K)** — picked alongside A, for jumping straight to one task.
Both share one matcher.

## Design
**Matcher** (`ui/src/search.ts`, pure, unit-tested): query trimmed, case-insensitive.
- `17` or `#17` → exact ID 17 ranked first, then tasks whose title contains "17".
- Other text → title contains the text. Results after the exact-ID hit keep the existing order (by id).
- Empty query → no search.

**IDs shown:** rows get a muted `#id` before the title; task detail shows `#id` next to the title.

**A. Search box** at the top of the task list pane (below the view header, above QuickAdd area or beside it — builder's call on layout).
- While non-empty: list shows matches from *all* tasks, flat (no due-date groups), each row with a status label; header reads "Search". Sidebar view highlight is kept but the list ignores it.
- Esc in the box or the clear (×) button empties it and returns to the current view. Clicking a sidebar view also clears it.
- No matches → "No tasks match “…”."

**C. Quick jump** — Cmd+K (macOS) / Ctrl+K, in-app only (not a global OS shortcut).
- Opens a small centered popup with an input and up to 8 matches (`#id`, title, status).
- ↑/↓ move, Enter opens the highlighted task (switches to the tasks view and selects it, whatever the current tab), Esc or clicking outside closes.

## Left to the builder
Exact styling, placement of the search box relative to QuickAdd, popup visuals (follow existing styles.css).
