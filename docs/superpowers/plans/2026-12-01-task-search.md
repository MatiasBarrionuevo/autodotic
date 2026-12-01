# Task Search Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Find any task in the desktop app by `#id` or part of its title, via a list search box and a Cmd/Ctrl+K quick-jump popup, and show task IDs in the UI.

**Architecture:** UI-only. App already holds every task in memory (`tasks: TaskListItem[]`); a pure matcher (`search.ts`) ranks them. `TaskList` gets a `query` prop that swaps the tab filter for search results; a new `QuickJump` popup reuses the matcher. No backend, Tauri command, or MCP changes.

**Tech Stack:** React 19, TypeScript, Vitest + Testing Library (`ui/`). Run tests from `ui/`: `pnpm vitest run <file>`.

**Spec:** `docs/superpowers/specs/2026-12-01-task-search-design.md`

## Global Constraints

- Matching is case-insensitive on the trimmed query, across all statuses.
- `17` or `#17` → task with id 17 first, then title-contains-"17" matches; other text → title contains text. Ties keep existing order (ascending id).
- Empty query → no search (normal view).
- IDs render as `#<id>`.
- Quick jump: Cmd+K (macOS) / Ctrl+K, in-app only, at most **8** results, ↑/↓ + Enter opens, Esc / outside click closes.
- Search empty state copy: `No tasks match “<query>”.`
- No new dependencies.

## Review Focus

1. Query of only `#` or whitespace → treated as empty, normal view, no crash. (Task 1 test)
2. Titles/queries with regex characters (`(`, `*`, `.`) → plain substring match, never a regex. (Task 1 test)
3. Leading zeros `#017` → matches id 17. (Task 1 test)
4. Cmd/Ctrl+K pressed while focus is in a text field (QuickAdd, title textarea) still opens the popup; pressing it again while open does not stack a second popup. (Task 4 test)
5. Opening a Done task from search/quick jump while on the Open tab shows its detail; the search query stays so the list doesn't jump. (Task 3 and 4 tests)

---

### Task 1: Matcher

**Files:**
- Create: `ui/src/search.ts`
- Test: `ui/src/search.test.ts`

**Interfaces:**
- Produces: `export function searchTasks<T extends Task>(tasks: T[], query: string): T[] | null` — `null` when the query is empty after trimming (and after stripping a lone `#`), otherwise the ranked matches (possibly `[]`).

- [ ] **Step 1: Write failing tests** (`search.test.ts`, use `mkTask` from `./fixtures`), tasks: `{1,"Fix login"}, {17,"Ship v2"}, {171,"Bump to 1.7"}, {5,"Ticket 17 follow-up"}, {9,"Call (mom) *today*"}`:
  - `searchTasks(ts, "")`, `"   "`, `"#"` → `null`
  - `"17"` and `"#17"` → ids `[17, 5]` (171's title "Bump to 1.7" doesn't contain "17"; exact id first, then title matches in id order)
  - `"#017"` → first id is 17
  - `"LOGIN"` → `[1]`
  - `"(mom) *"` → `[9]`
  - `"nothing"` → `[]`
- [ ] **Step 2: Run** `pnpm vitest run src/search.test.ts` → FAIL (module missing)
- [ ] **Step 3: Implement** — numeric test `/^#?\d+$/`; id via `parseInt(digits, 10)`; title match `title.toLowerCase().includes(text.toLowerCase())`; exact-id task removed from the title list so it isn't duplicated.
- [ ] **Step 4: Run** → PASS
- [ ] **Step 5: Commit** `feat(ui): task search matcher`

### Task 2: Show IDs and shared status labels

**Files:**
- Create: `ui/src/status.ts` — move `STATUS_LABEL` out of `TaskDetail.tsx` (and replace the duplicate map in `ProposalCard.tsx:64` if it is the same shape)
- Modify: `ui/src/views/TaskList.tsx` (Row), `ui/src/views/TaskDetail.tsx` (header near `status-chip`, line ~140), `ui/src/styles.css`
- Test: `ui/src/App.test.tsx`

**Interfaces:**
- Produces: `export const STATUS_LABEL: Record<Task["status"], string>` in `ui/src/status.ts`.
- Row renders `<span className="task-id">#{t.id}</span>` immediately before `.title` inside `.row-main`; detail header renders `<span className="task-id">#{task.id}</span>` before the status chip.

- [ ] **Step 1: Failing tests** — `it("shows each task's #id in the list")`: rendering App with task 42 → `within(row).getByText("#42")`. `it("shows the #id in task detail")`: open task 42 → detail contains `#42`.
- [ ] **Step 2: Run** `pnpm vitest run src/App.test.tsx` → new tests FAIL
- [ ] **Step 3: Implement**; `.task-id` muted, tabular-nums, small right margin. Existing tests that query rows by accessible name (`row-main` button) may need updating since the name now starts with `#42`—adjust those queries, don't weaken assertions.
- [ ] **Step 4: Run all UI tests** `pnpm vitest run` → PASS
- [ ] **Step 5: Commit** `feat(ui): show task ids in list and detail`

### Task 3: Search box (Approach A)

**Files:**
- Create: `ui/src/components/SearchBox.tsx`
- Modify: `ui/src/views/TaskList.tsx`, `ui/src/App.tsx`, `ui/src/styles.css`
- Test: `ui/src/App.test.tsx`

**Interfaces:**
- Consumes: `searchTasks` (Task 1), `STATUS_LABEL` (Task 2).
- Produces: `SearchBox({ value, onChange }: { value: string; onChange: (v: string) => void })` — `<input type="search" aria-label="Search tasks" placeholder="Search title or #id…">` plus a clear button `aria-label="Clear search"` shown when non-empty; Esc inside the input calls `onChange("")` and stops propagation (so App's Esc-closes-detail handler isn't also triggered — it already ignores inputs).
- `TaskList` gains `query?: string`. When `searchTasks(tasks, query)` is non-null: render one flat `<section aria-label="Search results">`, each Row also shows `STATUS_LABEL[t.status]` as a note; empty → `<p className="empty">No tasks match “{query.trim()}”.</p>`. Otherwise unchanged behavior.
- App: `const [query, setQuery] = useState("")`; SearchBox placed in the list pane above QuickAdd; when query non-empty the `<h2>` reads `Search` and the hint is hidden; clicking a sidebar view calls `setQuery("")`.

- [ ] **Step 1: Failing tests** (App.test.tsx, tasks: `{1,"Fix login",open}`, `{17,"Ship v2",done}`, `{5,"Ticket 17",open}`):
  - `it("searches all tasks by #id, including done")`: on Open tab type `#17` → results region lists rows in order `#17`, `#5`; row 17 shows `Done`; heading `Search`.
  - `it("searches by title, case-insensitive")`: type `login` → only `#1`.
  - `it("shows an empty message")`: type `zzz` → `No tasks match “zzz”.`
  - `it("Esc and clear button restore the view")`: type then Esc → Open tab list (no `Search` heading); same with `Clear search` button.
  - `it("picking a sidebar view clears the search")`.
  - `it("opening a result keeps the query")` (Review Focus 5): type `#17`, click row 17 → detail for 17 shown, input still `#17`.
- [ ] **Step 2: Run** → FAIL
- [ ] **Step 3: Implement** per Interfaces.
- [ ] **Step 4: Run** `pnpm vitest run` → PASS
- [ ] **Step 5: Commit** `feat(ui): search box across all tasks`

### Task 4: Quick jump (Approach C)

**Files:**
- Create: `ui/src/components/QuickJump.tsx`
- Modify: `ui/src/App.tsx`, `ui/src/styles.css`
- Test: `ui/src/components/QuickJump.test.tsx`, `ui/src/App.test.tsx`

**Interfaces:**
- Consumes: `searchTasks`, `STATUS_LABEL`.
- Produces: `QuickJump({ tasks, onOpen, onClose }: { tasks: Task[]; onOpen: (id: number) => void; onClose: () => void })` — `role="dialog" aria-label="Jump to task"`, autofocused input `aria-label="Jump to task"`, `role="listbox"` with up to 8 `role="option"` items (`#id`, title, status), first item `aria-selected` by default. ↑/↓ move selection (clamped), Enter calls `onOpen(selected.id)` then `onClose()`; Esc or mousedown on the backdrop calls `onClose()`; clicking an option opens it. Empty query shows no options.
- App: `const [jumpOpen, setJumpOpen] = useState(false)`; window keydown: `(e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k"` → `preventDefault()`, `setJumpOpen(true)` — works regardless of focused element (no input guard). `onOpen` = existing `openTask`.

- [ ] **Step 1: Failing tests**
  - QuickJump.test: `limits to 8 results` (10 tasks titled "task N", query `task`); `arrow keys and Enter open the highlighted task` (↓ then Enter → `onOpen` called with 2nd result id, `onClose` called); `Esc closes`; `backdrop click closes`.
  - App.test: `Ctrl+K opens quick jump even from the quick-add field` (focus QuickAdd input, `keyboard("{Control>}k{/Control}")` → dialog); `Meta+K opens it too`; `pressing it twice shows one dialog`; `opening a done task from quick jump on the Open tab shows its detail` (Review Focus 5).
- [ ] **Step 2: Run** → FAIL
- [ ] **Step 3: Implement** per Interfaces; style as a centered card over a dim backdrop using existing styles.css variables.
- [ ] **Step 4: Run** `pnpm vitest run` and `pnpm build` (type-check) from `ui/` → PASS
- [ ] **Step 5: Commit** `feat(ui): Cmd/Ctrl+K quick jump to task`

### Task 5: Manual check

- [ ] Run `pnpm tauri dev` from the repo root; verify IDs show, search box finds a Done task by `#id`, Cmd+K opens/jumps. Report anything off.
