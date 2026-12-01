import type { CheckDto, LauncherDto, ProposalDto, Task } from "./types";

export const NOW_ISO = "2026-11-28T10:00:00.000Z";

export function mkTask(over: Partial<Task> & { id: number; title: string }): Task {
  return {
    notes: "",
    status: "open",
    agent_policy: "human_only",
    due_at: null,
    remind_at: null,
    project: null,
    tags: [],
    created_by: "human",
    source: null,
    claim: null,
    handoff: { at: null, launcher_id: null, state: "none", handed_off_at: null },
    created_at: NOW_ISO,
    updated_at: NOW_ISO,
    ...over,
  };
}

export function mkCheck(over: Partial<CheckDto> = {}): CheckDto {
  return {
    id: 7,
    task_id: 1,
    def: {
      command: "echo  hi\n  curl -s example.com | grep ok",
      working_dir: "/tmp/work",
      schedule: { type: "interval", every_secs: 300 },
      conditions: [{ type: "exit_code", op: "eq", value: 0 }],
      combinator: "all",
      notify_mode: "on_match",
      timeout_secs: 60,
    },
    approval: "pending",
    approved_hash: null,
    approved_at: null,
    proposed_by: { agent: "claude-code" },
    paused: false,
    last_match: null,
    next_run_at: null,
    current_hash: "hash-abc",
    ...over,
  };
}

export function mkLauncher(over: Partial<LauncherDto> = {}): LauncherDto {
  return {
    id: 1,
    name: "claude",
    command: "claude -p 'work on task {id}'",
    working_dir: null,
    timeout_secs: 1800,
    is_default: false,
    enabled: true,
    created_at: NOW_ISO,
    updated_at: NOW_ISO,
    used_by: [],
    ...over,
  };
}

export function mkProposal(over: Partial<ProposalDto> = {}): ProposalDto {
  return {
    id: 1,
    task_id: 1,
    agent: "claude-code",
    changes: { status: { base: "open", value: "done" } },
    base_snapshot: {},
    version: 1,
    state: "open",
    reason: null,
    created_at: NOW_ISO,
    updated_at: NOW_ISO,
    decided_at: null,
    notified: false,
    stale_fields: [],
    ...over,
  };
}
