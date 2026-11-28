import type { CheckDto, Task } from "./types";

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
