import { NOTIFY_KINDS, LEVEL_MARKER } from "../notifyKinds";
import type { Level } from "../types";

interface Props {
  value: Record<string, Level>;
  onChange: (next: Record<string, Level>) => void;
}

const OFF_WARNING = "Not shown and not kept in Activity.";

const LEVELS: { level: Level; label: string; title?: string }[] = [
  { level: "urgent", label: "Urgent" },
  { level: "normal", label: "Normal" },
  { level: "quiet", label: "Quiet" },
  { level: "off", label: "Off", title: OFF_WARNING },
];

const isLevel = (v: unknown): v is Level => LEVELS.some((l) => l.level === v);

const name = (l: Level) => LEVELS.find((x) => x.level === l)!.label;

export default function NotificationLevels({ value, onChange }: Props) {
  const groups = [...new Set(NOTIFY_KINDS.map((k) => k.group))];

  function pick(key: string, def: Level, level: Level) {
    const next = { ...value };
    if (level === def) delete next[key];
    else next[key] = level;
    onChange(next);
  }

  return (
    <div className="notify-levels">
      {groups.map((g) => (
        <section key={g}>
          <h4>{g}</h4>
          {NOTIFY_KINDS.filter((k) => k.group === g).map((k) => {
            const stored = value[k.key];
            const level = isLevel(stored) ? stored : k.def;
            const marker = level === "urgent" || level === "normal" ? LEVEL_MARKER[level] : "";
            return (
              <div className="notify-row" key={k.key}>
                <span className="notify-kind">
                  {k.label}
                  <span className="muted mono"> {marker} {k.example}</span>
                </span>
                <select aria-label={k.label} value={level} onChange={(e) => pick(k.key, k.def, e.target.value as Level)}>
                  {LEVELS.map((l) => (
                    <option key={l.level} value={l.level} title={l.title}>{l.label}</option>
                  ))}
                </select>
                {level === "off" && <span className="muted">{OFF_WARNING}</span>}
                {level !== k.def && <span className="muted">default: {name(k.def)}</span>}
              </div>
            );
          })}
        </section>
      ))}
      <button onClick={() => onChange({})}>Reset to defaults</button>
    </div>
  );
}
