// All timestamps are UTC on the wire and local in the UI.

export function endOfLocalDay(now: Date = new Date()): Date {
  const d = new Date(now);
  d.setHours(23, 59, 59, 999);
  return d;
}

export function formatDateTime(iso: string): string {
  return new Date(iso).toLocaleString(undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  });
}

const pad = (n: number) => String(n).padStart(2, "0");

/** ISO instant -> value for `<input type="datetime-local">` (local time). */
export function toLocalInput(iso: string | null): string {
  if (!iso) return "";
  const d = new Date(iso);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(
    d.getHours(),
  )}:${pad(d.getMinutes())}`;
}

/** `datetime-local` value (local time) -> ISO instant, or null when empty. */
export function fromLocalInput(value: string): string | null {
  if (!value) return null;
  const d = new Date(value);
  return Number.isNaN(d.getTime()) ? null : d.toISOString();
}

const startOfLocalDay = (d: Date) => {
  const s = new Date(d);
  s.setHours(0, 0, 0, 0);
  return s;
};

/** Whole local days from `now`'s day to `iso`'s day (negative = past). */
export function dayOffset(iso: string, now: Date = new Date()): number {
  const ms = startOfLocalDay(new Date(iso)).getTime() - startOfLocalDay(now).getTime();
  return Math.round(ms / 86_400_000);
}

const time = (d: Date) => d.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });

/** Short, relative label for list rows: "Today 17:00", "Tomorrow 09:00", "Thu 17:00", "3 Dec". */
export function formatShort(iso: string, now: Date = new Date()): string {
  const d = new Date(iso);
  const off = dayOffset(iso, now);
  if (off === 0) return `Today ${time(d)}`;
  if (off === 1) return `Tomorrow ${time(d)}`;
  if (off === -1) return `Yesterday ${time(d)}`;
  if (off > 1 && off < 7) return `${d.toLocaleDateString(undefined, { weekday: "short" })} ${time(d)}`;
  return d.toLocaleDateString(undefined, {
    day: "numeric",
    month: "short",
    ...(d.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }),
  });
}

/** "in 1 h 30 min", "in 12 min", "5 min ago". */
export function formatRelative(iso: string, now: Date = new Date()): string {
  const diff = new Date(iso).getTime() - now.getTime();
  const mins = Math.round(Math.abs(diff) / 60_000);
  const h = Math.floor(mins / 60);
  const m = mins % 60;
  const span = mins < 1 ? "less than a minute" : h === 0 ? `${m} min` : m === 0 ? `${h} h` : `${h} h ${m} min`;
  return diff >= 0 ? `in ${span}` : `${span} ago`;
}

export const isOverdue = (iso: string | null, now: Date = new Date()) =>
  iso !== null && new Date(iso).getTime() < now.getTime();
