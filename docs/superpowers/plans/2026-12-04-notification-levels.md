# Notification Levels Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every notification gets a kind. Each kind has a level (Urgent / Normal / Quiet / Off), set in Settings, that decides whether it pops up, with which title marker and sound, and whether it lands in a new Activity list.

**Architecture:**
- **`dotic-core` owns the routing:** the `NotifyKind`/`Level` types and their defaults, per-level batching, and the new `notifications` table (shown to the user as "Activity"; the existing `activity` table is task history and is untouched). The scheduler routes every notification through one `deliver` path, which records Activity and filters out Quiet and Off before calling `Notifier`.
- **The app layer handles settings and presentation:** it keeps the levels in `settings.json` and passes them to the scheduler as a live closure, the same way the PR poll interval works. The Tauri notifier adds the 🔴/🔵 marker and the sound.
- **The UI** gets a Settings table and an Activity view.

**Tech Stack:** Rust (rusqlite + rusqlite_migration, tokio), Tauri 2 with tauri-plugin-notification 2.8, React/TypeScript, vitest.

**Spec:** docs/superpowers/specs/2026-12-04-notification-levels-design.md

## Global Constraints

- **Levels:**
  - Urgent: pop-up, title prefix `🔴 `, sound.
  - Normal: pop-up, title prefix `🔵 `, no sound.
  - Quiet: no pop-up; an Activity row that counts as unseen.
  - Off: nothing, and no Activity row.
- **Activity rows:** Urgent and Normal rows are written already seen. Only Quiet rows count as unseen. Test notifications are not recorded.
- **System notifications** (`notify_system`) are not configurable: always Normal with the `🔵 ` marker, and not recorded.
- **Batching:** Quiet and Off items are removed before batching. The rest are grouped by level, and more than 3 at one level in one batch become one summary at that level. Unbatched kinds stay individual.
- **Retention:** Activity rows older than 30 days are pruned on the first tick after startup and then at most once every 24 h.
- **Settings:**
  - `settings.json` gains `notification_levels: { <kind key>: "urgent"|"normal"|"quiet"|"off" }`.
  - A missing key means the default. An unknown key or value is ignored with an `eprintln!`, so a bad edit never stops the app.
  - Changes apply live, with no restart.
- **The check's notify mode** ("every run" or "on match") still decides *whether* a run notifies; the level decides *how*.
- **No new native code, and no MCP changes.** Agents never see or change levels.
- **Test commands:**
  - Rust: `CARGO_INCREMENTAL=0 cargo test -p dotic-core` and `cargo test -p auto-dotic` (src-tauri). In the cloud clone, src-tauri needs libwebkit2gtk-4.1-dev, libayatana-appindicator3-dev and librsvg2-dev.
  - UI: `cd ui && pnpm test` and `pnpm exec tsc --noEmit`.
- **Kind keys and defaults** (exact, in this order; the UI shows them in this order too):

| key | Settings label | group | default |
|---|---|---|---|
| `reminder` | Reminder | Tasks | urgent |
| `due_passed` | Due date passed | Tasks | urgent |
| `check_approval` | Check needs approval | Approvals | normal |
| `edit_approval` | Edit needs approval | Approvals | normal |
| `check_alert` | Check matched, failed or timed out | Checks | normal |
| `check_ok` | Check passed or recovered | Checks | quiet |
| `done_by_check` | Task done by its check | Checks | quiet |
| `handed_off` | Handed off to an agent | Agents | quiet |
| `agent_completed` | Agent completed the task | Agents | normal |
| `agent_incomplete` | Agent finished without completing | Agents | normal |
| `launch_failed` | Launch failed | Agents | urgent |
| `workspace_kept` | Workspace kept | Agents | normal |
| `unblocked` | Unblocked | Lifecycle | normal |
| `blocker_abandoned` | Blocker cancelled or PR closed unmerged | Lifecycle | normal |
| `ready_for_review` | Ready for your review | Lifecycle | normal |
| `pr_merged` | PR merged (task done) | Lifecycle | quiet |
| `pr_closed` | PR closed (task back to Open) | Lifecycle | normal |
| `pr_needs_look` | PR needs a look | Lifecycle | normal |
| `pr_check_failed` | Can't check PR | Lifecycle | quiet |

## Review Focus

1. **Bad levels in `settings.json`** (`"launch_failed": "loud"`, `"foo": "urgent"`, `notification_levels` not an object): the app starts, those entries fall back to defaults, and the other settings still load. *(Task 4: `settings_bad_levels_fall_back`)*
2. **A mixed batch:** 2 Urgent and 5 Normal lifecycle items in one tick give 2 Urgent pop-ups plus one Normal summary, never one Normal summary of 7. *(Task 3: `mixed_levels_never_fold_urgent_into_summary`)*
3. **Every item is in Activity:** each notification behind a summary is still recorded individually, and Quiet items in a summarised batch never count toward the summary. *(Task 3: `summary_records_each_item`, `quiet_items_do_not_count_toward_summary`)*
4. **Old queued notices:** `lifecycle_notices` rows queued before the upgrade (no kind) are still delivered, at the `pr_needs_look` level. *(Task 2: `migration_012_keeps_queued_notices`)*
5. **Live settings:** changing a level in Settings affects the very next notification without a restart. *(Task 3: `levels_are_read_at_each_delivery`)*

---

### Task 1: Notification kinds and levels in core

**Files:**
- Modify: `crates/dotic-core/src/notify.rs`
- Test: `crates/dotic-core/tests/notify_levels.rs`

**Interfaces:**
- Produces (all in `dotic_core::notify`):
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum Level { Urgent, Normal, Quiet, Off }`, with `Level::parse(&str) -> Option<Level>` and `Level::key(self) -> &'static str`.
  - `pub enum NotifyKind { Reminder, DuePassed, CheckApproval, EditApproval, CheckAlert, CheckOk, DoneByCheck, HandedOff, AgentCompleted, AgentIncomplete, LaunchFailed, WorkspaceKept, Unblocked, BlockerAbandoned, ReadyForReview, PrMerged, PrClosed, PrNeedsLook, PrCheckFailed }`
    - Same derives as `Level`.
    - `pub const ALL: [NotifyKind; 19]`, in the table's order.
    - `key(self) -> &'static str`, `parse(&str) -> Option<NotifyKind>`, `default_level(self) -> Level`.
  - `#[derive(Debug, Clone, Default, PartialEq)] pub struct Levels(HashMap<NotifyKind, Level>)`
    - `Levels::get(&self, k) -> Level` returns the override or `k.default_level()`.
    - `Levels::from_map(&BTreeMap<String, String>) -> Levels` skips unknown keys and values with `eprintln!`.
    - `Levels::all(level) -> Levels` sets every kind to one level; it's used by tests.
  - `Notification` gains `pub kind: NotifyKind` and `pub level: Level`. The `title`, `body` and `task_id` fields are unchanged.
    - The scheduler fills in `level`. A `Notifier` only ever receives Urgent or Normal.

- [ ] **Step 1: Write the failing tests** in `tests/notify_levels.rs`:
  - `defaults_match_spec`: assert `NotifyKind::ALL.map(|k| (k.key(), k.default_level()))` equals the 19 rows of the Global Constraints table.
  - `keys_round_trip`: for every kind, `NotifyKind::parse(k.key()) == Some(k)`. Same for the four levels.
  - `from_map_overrides_and_ignores_junk`: the map `{"launch_failed":"quiet","reminder":"loud","nope":"urgent"}` gives `get(LaunchFailed)==Quiet`, `get(Reminder)==Urgent` (the default), and every other kind at its default.
- [ ] **Step 2: Run them and confirm they fail.**
  - Run: `cargo test -p dotic-core --test notify_levels`
  - Expected: compile errors, because `NotifyKind` is undefined.
- [ ] **Step 3: Implement the types in `notify.rs`.**
  - Add `kind` and `level` to `Notification`.
  - Fix the compile errors at existing `Notification { .. }` constructions in `scheduler.rs`. For now use `NotifyKind::PrNeedsLook` and `Level::Normal` there; Task 3 sets the real kinds.
- [ ] **Step 4: Run the new tests and the whole crate.**
  - Run: `cargo test -p dotic-core`
  - Expected: all pass. Existing tests only read `title`, `body` and `task_id`.
- [ ] **Step 5: Commit:** `feat(core): notification kinds and levels`

### Task 2: Notifications table (the Activity list), kinded lifecycle notices (migration 012)

**Files:**
- Create: `crates/dotic-core/migrations/012_notification_levels.sql`, `crates/dotic-core/src/store/notifications.rs`, `crates/dotic-core/src/service/notifications.rs`
- Modify: `crates/dotic-core/src/store/mod.rs` (register 012 and the module), `crates/dotic-core/src/service.rs` (`mod notifications;`, the `check_completed` notice at ~l.825, `data_fingerprint`), `crates/dotic-core/src/store/lifecycle.rs` (`push_notice`, `take_notices`, `LifecycleNotice`), `crates/dotic-core/src/service/lifecycle.rs` (every `push_notice` call, `take_lifecycle_notices`)
- Test: `crates/dotic-core/tests/store_notifications.rs`, `crates/dotic-core/tests/migration_012.rs`

**Interfaces:**
- Consumes: `NotifyKind` and `Level` (Task 1).
- Produces:
  - Migration SQL (exact):
    ```sql
    ALTER TABLE lifecycle_notices ADD COLUMN kind TEXT NOT NULL DEFAULT 'pr_needs_look';
    CREATE TABLE notifications (
        id         INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id    INTEGER REFERENCES tasks(id) ON DELETE CASCADE,
        kind       TEXT NOT NULL,
        level      TEXT NOT NULL,
        title      TEXT NOT NULL,
        body       TEXT NOT NULL,
        created_at TEXT NOT NULL,
        seen_at    TEXT
    );
    CREATE INDEX notifications_created ON notifications(created_at);
    CREATE INDEX notifications_unseen ON notifications(id) WHERE seen_at IS NULL;
    ```
  - `pub struct NotificationRecord { pub id: i64, pub task_id: Option<i64>, pub kind: NotifyKind, pub level: Level, pub title: String, pub body: String, pub created_at: DateTime<Utc>, pub seen: bool }` (Serialize), in `dotic_core::model`.
  - Service methods (all `Result`):
    - `record_notifications(&self, items: &[Notification]) -> Result<()>` writes one transaction. A Quiet item gets `seen_at = NULL`; Urgent and Normal get `seen_at = now`; Off items are skipped.
    - `list_notifications(&self, limit: usize) -> Result<Vec<NotificationRecord>>` returns newest first.
    - `unseen_notification_count(&self) -> Result<usize>`
    - `mark_notifications_seen(&self) -> Result<()>`
    - `prune_notifications(&self, older_than: DateTime<Utc>) -> Result<usize>`
  - `ldb::push_notice(tx, task_id, kind: NotifyKind, body, now)`
  - `take_lifecycle_notices() -> Result<Vec<(Task, NotifyKind, String)>>`. A kind that fails to parse becomes `PrNeedsLook`.
  - `data_fingerprint` also covers `(SELECT max(id) FROM notifications)` and the unseen count, so a new row or a "mark seen" makes the app publish a change.
- Kind for each existing `push_notice` call:

| Call site | Kind |
|---|---|
| "#n is unblocked" (lifecycle.rs ~439, ~629) | `Unblocked` |
| "blocker … was cancelled" and the PR-blocker closed equivalents (~447, ~635) | `BlockerAbandoned` |
| "#n is ready for your review" (~492) | `ReadyForReview` |
| merged and the task went done | `PrMerged` |
| closed and the task went back to Open | `PrClosed` |
| "merged before it was linked" and "merged but the task is still …" | `PrNeedsLook` |
| "Can't check PR" (~924) | `PrCheckFailed` |
| `#n done (check matched)` in service.rs (~825) | `DoneByCheck` |

  The implementer classifies ~569, ~597, ~651 and ~655 by their text, using this table.

- [ ] **Step 1: Write the failing tests.** ("activity rows" in test names and in Task 3 mean rows of the new `notifications` table.)
  - `store_notifications.rs`:
    - `quiet_is_unseen_others_seen`: record one Urgent, one Normal, one Quiet and one Off item. `list_notifications(10)` has 3 rows, newest first, and `unseen_notification_count()==1`. After `mark_notifications_seen()` the count is 0.
    - `prune_drops_only_old_rows`: with a FakeClock, record rows 31 days and 1 day before now. `prune_notifications(now - 30 days)` returns 1, and one row is left.
    - `deleting_task_deletes_its_activity`
    - `lifecycle_notice_keeps_kind`: `push_notice(.., Unblocked, ..)`, then `take_lifecycle_notices()` returns `Unblocked`.
    - `new_activity_changes_fingerprint`
  - `migration_012.rs`:
    - `migration_012_keeps_queued_notices`: open a DB migrated to 011 and insert a `lifecycle_notices` row, following the pattern in `tests/migration_008.rs`. Migrate to latest: `take_lifecycle_notices()` returns the row with kind `PrNeedsLook`.
- [ ] **Step 2: Run them and confirm they fail.**
  - Run: `cargo test -p dotic-core --test store_notifications --test migration_012`
  - Expected: compile errors.
- [ ] **Step 3: Implement the migration, the store, the service methods and the call-site kinds.**
- [ ] **Step 4: Run the crate.**
  - Run: `cargo test -p dotic-core`
  - Expected: all pass.
- [ ] **Step 5: Commit:** `feat(core): notifications table and kinded lifecycle notices`

### Task 3: Scheduler routes every notification by level

**Files:**
- Modify: `crates/dotic-core/src/scheduler.rs`
- Test: `crates/dotic-core/tests/scheduler_levels.rs`

**Interfaces:**
- Consumes: `Levels`, `NotifyKind` and `Notification` (Task 1); `record_notifications`, `prune_notifications` and `take_lifecycle_notices` (Task 2).
- Produces:
  - `pub type LevelsFn = Arc<dyn Fn() -> Levels + Send + Sync>;`
  - `Scheduler::with_levels(self, levels: LevelsFn) -> Self`. Without it, the scheduler uses `Levels::all(Level::Normal)`, so the existing scheduler tests keep their pop-ups.
  - `fn deliver(&self, notes: Vec<Notification>, summary: Option<&dyn Fn(usize) -> String>) -> usize` (private) is the only caller of `self.notifier.notify`. It returns the number of pop-ups.
    - It reads `levels()` once per call and sets `level` on each note. It drops Off items and calls `record_notifications` with the rest.
    - It removes Quiet items, then groups the remainder by level, Urgent first.
    - With `summary` given, a group of more than 3 becomes one `Notification { kind: first item's kind, level, title: "AuTo-DoTic", body: summary(n), task_id: first item's task_id }`. Otherwise every item is sent.
  - `notify_task(&self, task, kind: NotifyKind, body: String)` becomes `deliver(vec![..], None)`.
  - Kinds at the call sites:
    - The reminder is `Reminder`, the due batch `DuePassed`, the check approvals `CheckApproval` and the edit proposals `EditApproval`.
    - Lifecycle notices use their stored kind.
    - Check runs use the new `fn run_kind(out, matched, decision) -> NotifyKind`: timed out, failed to run, or matched gives `CheckAlert`; passed or recovered gives `CheckOk`. Same branches as `run_body`.
    - The hand-off fired is `HandedOff`. Launch outcomes: Completed is `AgentCompleted`, Incomplete is `AgentIncomplete`, and Failed or Interrupted is `LaunchFailed`. `handoff_refused` and the other "Launch failed" sites (~887, ~1169) are also `LaunchFailed`.
    - The kept-workspace notice is `WorkspaceKept`.
  - Prune: the tick calls `prune_notifications(now - 30 days)` when the last prune was more than 24 h ago or never happened. The time is kept in a `Mutex<Option<DateTime<Utc>>>` on the scheduler, using the service's clock.

- [ ] **Step 1: Write the failing tests** in `scheduler_levels.rs`, using `RecordingNotifier` and FakeClock like `tests/scheduler_lifecycle_notify.rs`:
  - `quiet_kind_records_without_popup`: levels with `Reminder: Quiet`. A due reminder gives 0 pop-ups and 1 unseen activity row.
  - `off_kind_leaves_no_trace`: with `Reminder: Off`, a due reminder gives 0 pop-ups and 0 activity rows.
  - `popups_carry_level`: with the defaults, a reminder pop-up has `level == Urgent`, and an approval-needed pop-up has `level == Normal`.
  - `mixed_levels_never_fold_urgent_into_summary`: set `Unblocked: Urgent` and `ReadyForReview: Normal`, and queue 2 unblocked and 5 ready notices. One tick gives exactly 3 pop-ups: the 2 Urgent items individually, plus 1 Normal one with body `"5 task updates"`.
  - `summary_records_each_item`: 5 due tasks give 1 pop-up and 5 activity rows.
  - `quiet_items_do_not_count_toward_summary`: set `Unblocked: Quiet` and queue 2 ready and 3 unblocked notices. That gives 2 individual pop-ups, no summary, and 3 unseen rows.
  - `levels_are_read_at_each_delivery`: a `LevelsFn` backed by an `Arc<Mutex<Levels>>`. Change `Reminder` to Quiet between two ticks with two reminders. The first gives a pop-up, the second doesn't.
  - `check_run_kinds`: one passing run in "always" mode gives no pop-up with the default levels (CheckOk is Quiet). One matching run gives a Normal pop-up.
  - `prunes_once_a_day`: an old row is pruned on the first tick. Insert another old row and tick again 1 h later: it stays. Tick 25 h later: it's gone.
- [ ] **Step 2: Run them and confirm they fail.**
  - Run: `cargo test -p dotic-core --test scheduler_levels`
  - Expected: compile error, because `with_levels` is undefined.
- [ ] **Step 3: Implement `with_levels`, `deliver`, `run_kind`, the call-site kinds and the prune.** Replace `notify_batch` with `deliver(notes, Some(&summary))`.
- [ ] **Step 4: Run the crate.**
  - Run: `cargo test -p dotic-core`
  - Expected: all pass, including the existing scheduler tests, which use the all-Normal default.
- [ ] **Step 5: Commit:** `feat(core): route notifications by level with activity`

### Task 4: App layer: settings, marker and sound, commands, tray

**Files:**
- Modify: `src-tauri/src/settings.rs`, `src-tauri/src/startup.rs` (the `.with_levels(..)` next to `.with_gh`), `src-tauri/src/notifier.rs`, `src-tauri/src/commands.rs`, `src-tauri/src/main.rs` (register commands), `src-tauri/src/tray.rs`

**Interfaces:**
- Consumes: `Levels::from_map` and `Level` (Task 1); the activity service methods (Task 2); `Scheduler::with_levels` (Task 3).
- Produces:
  - `Settings.notification_levels: BTreeMap<String, String>` with `#[serde(default, deserialize_with = "lenient_levels")]`. A non-object value becomes empty with an `eprintln!`; non-string values are dropped. `validate()` does not reject unknown entries.
  - The `startup.rs` levels closure: `Levels::from_map(&settings.lock().notification_levels)`.
  - `pub fn popup_title(level: Level, title: &str) -> String` in notifier.rs: `"🔴 "` or `"🔵 "` plus the title.
    - `TauriNotifier::notify` uses it and adds `.sound("default")` only for Urgent.
    - `notify_system` uses `popup_title(Level::Normal, "AuTo-DoTic")` as its title.
  - Commands:
    - `test_notification(level: Level)` accepts Urgent or Normal and refuses anything else with `"Only Urgent and Normal can be tested"`. It is not recorded.
    - `list_notifications() -> Vec<NotificationRecord>` returns at most 200 rows.
    - `mark_notifications_seen()` calls `publish_change`.
  - Tray:
    - `TrayCounts` gains `new_updates: usize` (unseen count).
    - A new enabled menu item with id `activity` and text `"{n} new updates"` (`"1 new update"` when n is 1) goes after "to approve".
    - Clicking it shows the window and emits `pub const OPEN_ACTIVITY: &str = "open-activity"`.

- [ ] **Step 1: Write the failing tests.**
  - In `settings.rs` tests, `settings_bad_levels_fall_back`:
    - JSON `{"pr_poll_minutes": 30, "notification_levels": "loud"}` loads with `pr_poll_minutes == 30` and an empty map.
    - `{"notification_levels": {"launch_failed": "quiet", "x": 3}}` keeps only `launch_failed`.
    - A missing `notification_levels` gives an empty map.
  - In `notifier.rs`, `popup_title_marks_level`: `popup_title(Level::Urgent, "Fix")` is `"🔴 Fix"`, and Normal gives `"🔵 Fix"`.
  - In `tray.rs`, `counts_new_updates_from_unseen_quiet`: record a Quiet and a Normal row, and `counts(..).new_updates == 1`.
- [ ] **Step 2: Run them and confirm they fail.**
  - Run: `cargo test -p auto-dotic`
  - Expected: compile errors.
- [ ] **Step 3: Implement the settings field, the closure wiring, the notifier, the commands and the tray item.**
- [ ] **Step 4: Run the tests.**
  - Run: `cargo test -p auto-dotic && cargo build -p auto-dotic`
  - Expected: all pass, with 0 warnings.
- [ ] **Step 5: Commit:** `feat(app): notification level settings, markers, activity commands, tray`

### Task 5: UI: Notifications section in Settings

**Files:**
- Create: `ui/src/notifyKinds.ts`, `ui/src/components/NotificationLevels.tsx`, `ui/src/components/NotificationLevels.test.tsx`
- Modify: `ui/src/types.ts` (`Settings.notification_levels: Record<string, Level>`, `type Level = "urgent" | "normal" | "quiet" | "off"`), `ui/src/api.ts` (`testNotification(level: "urgent" | "normal")`), `ui/src/views/Settings.tsx`, `ui/src/views/Settings.test.tsx`, `ui/src/fixtures.ts`

**Interfaces:**
- Consumes: the `set_settings`/`get_settings` shape and `test_notification { level }` (Task 4).
- Produces:
  - `export const NOTIFY_KINDS: { key: string; label: string; group: string; example: string; def: Level }[]` holds the 19 rows from Global Constraints, in order. Example text comes from the spec's §5 "Today's text" column.
  - `export const LEVEL_MARKER = { urgent: "🔴", normal: "🔵" }`
  - `<NotificationLevels value={Record<string, Level>} onChange={(next) => void} />`
    - One row per kind, grouped under the group headings.
    - Each row has a select labelled with the kind label: Urgent / Normal / Quiet / Off.
    - The Off option's title text is "Not shown and not kept in Activity."
    - A row that differs from its default shows muted `default: Normal`.
    - "Reset to defaults" calls `onChange({})`.
    - Only overrides are stored: picking the default removes the key.

Settings embeds the component in a new "Notifications" section, saved with the existing Save. It replaces "Send test notification" with "Test Urgent" and "Test Normal". The macOS note under it reads exactly: "Whether pop-ups stay on screen is set in macOS: System Settings → Notifications → AuTo-DoTic (Terminal while running `pnpm tauri dev`). Alerts stay until dismissed; Banners disappear."

- [ ] **Step 1: Write the failing tests.**
  - `NotificationLevels.test.tsx`:
    - `renders_all_kinds_grouped`: 19 selects and 5 group headings.
    - `choosing_default_removes_override`: start with `{launch_failed: "quiet"}`, choose Urgent, and `onChange` gets `{}`.
    - `shows_default_hint_when_overridden`
    - `reset_clears`
  - A Vitest test that `NOTIFY_KINDS.map(k => [k.key, k.def])` equals the Global Constraints table, so it mirrors Task 1's `defaults_match_spec`.
  - `Settings.test.tsx`: `test_buttons_send_level` checks that "Test Urgent" invokes `test_notification` with `{ level: "urgent" }`. Saving includes `notification_levels`.
- [ ] **Step 2: Run them and confirm they fail.**
  - Run: `cd ui && pnpm test`
  - Expected: new tests fail.
- [ ] **Step 3: Implement the component and the Settings changes.**
- [ ] **Step 4: Run the tests and the type check.**
  - Run: `cd ui && pnpm test && pnpm exec tsc --noEmit`
  - Expected: all pass, and tsc is clean.
- [ ] **Step 5: Commit:** `feat(ui): notification levels in Settings`

### Task 6: UI: Activity view

**Files:**
- Create: `ui/src/views/Activity.tsx`, `ui/src/views/Activity.test.tsx`
- Modify: `ui/src/App.tsx` (an "Activity" rail item directly under Approvals, with a `rail-count` of unseen rows, and an `onOpenActivity` listener), `ui/src/api.ts` (`listNotifications`, `markNotificationsSeen`, `onOpenActivity`, `EVENTS.openActivity = "open-activity"`), `ui/src/types.ts` (`NotificationRecord`, mirroring Task 2), `ui/src/fixtures.ts`, `ui/src/App.test.tsx`

**Interfaces:**
- Consumes: the `list_notifications` and `mark_notifications_seen` commands and the `open-activity` event (Task 4); `LEVEL_MARKER` (Task 5).
- Produces:
  - `<Activity version={number} onOpenTask={(id) => void} onSeen={() => void} />` lists the rows newest first.
    - Each row shows the marker (🔴, 🔵, or a muted dot for Quiet), the `#id` title, the body and a relative time.
    - An unseen row is bold. A row with a task opens it.
    - On mount, the view calls `markNotificationsSeen()` and then `onSeen()`.
    - The empty state reads "Nothing yet. Quiet notifications land here instead of popping up."
  - The rail count comes from `listNotifications()` filtered by `!seen`, refreshed with the other counts.

- [ ] **Step 1: Write the failing tests.**
  - `Activity.test.tsx`: `lists_newest_first_with_markers`, `opening_marks_seen`, `row_opens_task`, `empty_state`
  - `App.test.tsx`: `activity_rail_shows_unseen_count`, `open_activity_event_switches_view`
- [ ] **Step 2: Run them and confirm they fail.**
  - Run: `cd ui && pnpm test`
- [ ] **Step 3: Implement the view, the rail item and the listener.**
- [ ] **Step 4: Run the tests and the type check.**
  - Run: `cd ui && pnpm test && pnpm exec tsc --noEmit`
  - Expected: all pass.
- [ ] **Step 5: Commit:** `feat(ui): Activity view and rail count`

### Task 7: README and manual check on the Mac

**Files:**
- Modify: `README.md` ("## Notifications" section, plus new "Try it" steps)

- [ ] **Step 1: Rewrite "## Notifications"** to cover:
  - the four levels, the markers and the sound
  - the default table
  - batching per level
  - Activity: what is unseen, and the 30-day retention
  - the macOS Alerts/Banners note
  - that Off leaves no record
- [ ] **Step 2: Add "Try it" steps 31-35:**
  - Test Urgent and Test Normal show 🔴 with sound and 🔵 silent.
  - Set Reminder to Quiet; a reminder lands in Activity and the tray shows "1 new update".
  - Opening Activity clears the count.
  - Set something to Off and confirm nothing appears.
  - Put a bad value in `settings.json`; the app still starts.
- [ ] **Step 3: Run all suites once more.**
  - Run: `CARGO_INCREMENTAL=0 cargo test --workspace && cd ui && pnpm test && pnpm exec tsc --noEmit`
  - Expected: all pass, with 0 warnings.
- [ ] **Step 4: Commit:** `docs: notification levels in README`
