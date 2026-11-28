import type { AgentPolicy } from "../types";

interface Props {
  policy: AgentPolicy;
  /** When given, the badge is a button that flips the policy. */
  onToggle?: (next: AgentPolicy) => void;
}

export default function PolicyBadge({ policy, onToggle }: Props) {
  const agentOk = policy === "agent_ok";
  const label = agentOk ? "🤖 agent-ok" : "👤 human-only";
  if (!onToggle) return <span className={`badge policy ${policy}`}>{label}</span>;
  return (
    <button
      type="button"
      className={`badge policy ${policy}`}
      aria-label="Toggle agent policy"
      onClick={() => onToggle(agentOk ? "human_only" : "agent_ok")}
    >
      {label}
    </button>
  );
}
