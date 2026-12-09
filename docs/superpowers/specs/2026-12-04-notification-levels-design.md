# Notification levels — design

Date: 2026-12-04 · Status: draft for Matias's approval

## 1. Intent

Every notification AuTo-DoTic sends looks and behaves the same, and with the
macOS "Alerts" style each one stays on screen until it is dismissed. For minor
events that is overkill. Matias wants **levels**: important events should get
attention, minor ones should stay out of the way, and he should be able to
choose which is which.

## 2. Decisions Matias made

- **A notification's level depends only on its kind of event** (reminder, due
  passed, launch failed…). Per-task importance is out for now.
- **How long a notification stays on screen is left to macOS.** The app does not
  try to keep some on screen and clear others. Matias picks Alerts or Banners
  for the app in System Settings → Notifications, and every pop-up follows that.
- **Levels are told apart by a coloured emoji at the start of the title, plus
  sound** (option 1 of three). Colour of the notification itself is impossible
  on macOS. A badge image (option 2) was rejected for now as unverified and
  fragile.

## 3. Goals, non-goals, anti-goals

**Goals**
- Four levels, each set per kind of event in Settings, with sensible defaults.
- You can tell an Urgent pop-up from a Normal one at a glance, even with sound off.
- Minor events can stop popping up entirely without being lost.

**Non-goals**
- Per-task or per-project importance.
- Controlling whether a pop-up stays on screen, repeating Urgent ones until
  acknowledged, or auto-clearing delivered notifications.
- Quiet hours, snooze or Focus-mode integration.
- Custom sounds or images per level.
- Agents changing levels via MCP.

**Anti-goals** (failure even if it technically works)
- An Urgent event gets missed because it was batched into a Normal summary,
  or downgraded without Matias choosing that.
- A Quiet event disappears without a trace: it must still be findable. (Off is
  the explicit "I don't want this" choice; see §8.)
- The Settings table becomes a wall of cryptic internal names.

## 4. Levels

| Level | Pop-up | Title marker | Sound | Activity list |
|---|---|---|---|---|
| **Urgent** | yes | `🔴 ` | yes (system default sound) | yes |
| **Normal** | yes | `🔵 ` | none | yes |
| **Quiet** | no | — | — | yes, and counts as unread |
| **Off** | no | — | — | no |

Example pop-ups:

```
🔴 Fix login error
   ⚠️ Launch failed for #12: no branch prefix set

🔵 Update README
   ⏰ reminder
```

The emojis already in bodies (⚠️ 🤖 ✅ 📅 ⏰ 🔔) stay: they say *what*
happened, while the title marker says *how important* it is.

## 5. Kinds of event and default levels

Every place that sends a notification today gets a kind. The labels are what
Settings shows. Each row also shows an example of the text.

| Group | Kind (Settings label) | Today's text (example) | Default |
|---|---|---|---|
| Tasks | Reminder | `⏰ reminder` | Urgent |
| Tasks | Due date passed | `📅 due` (and `· check stopped, never matched`) | Urgent |
| Approvals | Check needs approval | `Approval needed: …` / `X proposed: …` | Normal |
| Approvals | Edit needs approval | `X proposes N changes` | Normal |
| Checks | Check matched, failed or timed out | `⚠ condition matched: …`, `⚠ check failed to run`, `⚠ check timed out` | Normal |
| Checks | Check passed or recovered | `✓ check passed`, `✓ recovered` | Quiet |
| Checks | Task done by its check | `#n done (check matched)` | Quiet |
| Agents | Handed off to an agent | `🤖 Handed #n to an agent (launcher)` | Quiet |
| Agents | Agent completed the task | `✅ #n completed by an agent` | Normal |
| Agents | Agent finished without completing | `🤖 Agent finished without completing #n` | Normal |
| Agents | Launch failed | `⚠️ Launch failed for #n: …` (all three call sites) | Urgent |
| Agents | Workspace kept | `Kept workspace for #n: …` | Normal |
| Lifecycle | Unblocked | `#n is unblocked` | Normal |
| Lifecycle | Blocker cancelled or PR closed unmerged | `#n's blocker #m was cancelled`, PR-blocker equivalent | Normal |
| Lifecycle | Ready for your review | `#n is ready for your review` | Normal |
| Lifecycle | PR merged (task done) | PR merged → done | Quiet |
| Lifecycle | PR closed (task back to Open) | PR closed → open | Normal |
| Lifecycle | PR needs a look | `merged before it was linked…`, `merged but the task is still …` | Normal |
| Lifecycle | Can't check PR | `Can't check PR …: …` | Quiet |

**System notifications** (MCP server failed to start, settings errors) are
not configurable. They are always Normal with the marker, because Off would
hide a broken app.

"Send test notification" in Settings becomes two buttons: **Test Urgent** and
**Test Normal**. They show the real marker and sound.

The check-level notify mode ("every run" vs "on match") is unchanged. It still
decides *whether* a run produces a notification, and the level then decides
*how* it is delivered.

## 6. Batching

Today, more than 3 notifications of one batch (due, check approvals, edit
approvals, lifecycle) in one tick become one summary. New rules:

1. Quiet and Off items are taken out first: they never pop up, so they never
   count toward a summary. Quiet ones still go to Activity one by one.
2. The rest are grouped **by level**. More than 3 at one level within a batch
   become one summary at that level. Urgent items are never folded into a Normal
   summary.
   Example: 2 Urgent and 5 Normal lifecycle items become 2 Urgent pop-ups plus
   one `🔵 AuTo-DoTic — 5 task updates`.
3. Unbatched kinds (hand-offs, launch outcomes, workspace kept, check runs) stay
   individual, as today.

## 7. Activity list

There is no app-wide list of events today, only each task's history. Quiet
needs one, so:

- **Storage:** a new `notifications` table (migration 012; `activity` is already the task-history table): id, task_id (nullable,
  for system items), kind, level, title and body as sent (without the marker),
  created_at, seen_at. Every notification at Urgent, Normal or Quiet is
  recorded; Off is not. If a summary is sent, each item it stands for is
  recorded individually.
- **Retention:** rows older than 30 days are pruned on startup and once a day.
- **UI:** an **Activity** rail item under Approvals, with a count of unseen
  rows. Only Quiet rows count as unseen: Urgent and Normal rows are written
  already seen, since their pop-up was the notice. *(Claude's call.)* It is a newest-first list with the level marker, task `#id` and title,
  body, and relative time. Clicking a row opens the task. Rows count as seen
  when the Activity view is opened; there is no per-row read state.
- **Tray:** the tray menu gets an "N new updates" line (unseen Quiet count),
  next to the existing due-today and to-approve counts. Clicking it opens
  Activity.

Showing Urgent and Normal as well as Quiet means Activity is the one place to
look back at everything. The unseen count is what makes Quiet items noticeable
without a pop-up. Test notifications are not recorded.

## 8. Settings

- New **Notifications** section in Settings: the table from §5, grouped by
  the Group column. Each row has the label, an example of the text, and a
  segmented control or select (Urgent / Normal / Quiet / Off). A row whose level
  differs from its default shows the default in muted text. **Reset to
  defaults** is at the bottom.
- Below the table: the two test buttons, and a note: "Whether pop-ups stay on
  screen is set in macOS: System Settings → Notifications → AuTo-DoTic (Terminal
  while running `pnpm tauri dev`). Alerts stay until dismissed; Banners
  disappear."
- **Off means not recorded anywhere.** *(Claude's call.)* Some kinds (check
  passed, can't check PR, workspace kept, hand-off fired, approval prompts) leave
  no task-history entry today, and this feature doesn't add any. The Off option's
  help text says: "Not shown and not kept in Activity." Use Quiet to keep a
  record without a pop-up.
- **Storage:** `settings.json` gains `notification_levels`, a map from kind key
  (snake_case, e.g. `launch_failed`) to level. Missing keys use the default, and
  unknown keys or values are ignored with a log line, so a bad edit never stops
  the app.
- **Live:** saving applies to the next notification without a restart.

## 9. Constraints

- macOS first (Tauri 2, `tauri-plugin-notification` 2.8 over `notify-rust` /
  `mac-notification-sys`). No native code is added for this feature.
- In `pnpm tauri dev` notifications are posted as Terminal, so the macOS style
  setting there is Terminal's.
- Existing rules hold: core logic in `dotic-core` with tests; the
  `Notifier` trait stays the single exit to the OS; Off never removes the
  task-history entries that already exist.

## 10. Approaches considered

1. **Delegate persistence to macOS; title emoji + sound per level.** Chosen:
   no native code, works the same in dev and in the built app, and is readable
   with sound off.
2. **Badge image per level** (content image on the notification). Rejected for
   now: unverified that the plugin passes images on macOS, may need direct
   native code, and may not show in dev. It can be added later on top of 1.
3. **Subtitle text label ("Urgent").** Clear but easy to miss; not needed with
   the emoji.

Rejected before that: having the app keep Urgent on screen and clear Normal
itself (needs deprecated macOS APIs), and making Urgent repeat until
acknowledged (Matias prefers to leave on-screen behaviour to the OS).

## 11. Left to the builder

- Where the kind → level lookup lives (my suggestion: `dotic-core` owns the
  `NotifyKind` enum, defaults, batching and the `activity` table; the app passes
  the levels from settings into the scheduler through a shared, swappable
  handle). Whether `Notification` gains `kind`, or the notifier receives a
  resolved level as well.
- How lifecycle notices carry their kind: probably a `kind` column on
  `lifecycle_notices` (part of migration 012) instead of parsing the body.
- Exact kind keys, label wording and grouping in Settings.
- The tray and Activity refresh mechanism (reuse the existing refresh/version
  pattern).
- Which sound name to pass for Urgent so macOS plays its default sound.
