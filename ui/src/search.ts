import type { Task } from "./types";

/**
 * Find tasks by `#id` or part of the title (case-insensitive, any status).
 * `17` / `#17` puts task 17 first, then titles containing "17".
 * Returns null when there is nothing to search for.
 */
export function searchTasks<T extends Task>(tasks: T[], query: string): T[] | null {
  const q = query.trim();
  const text = (q.startsWith("#") ? q.slice(1) : q).trim();
  if (text === "") return null;

  const numeric = /^#?\d+$/.test(q);
  const needle = (numeric ? text : q).toLowerCase();
  const id = numeric ? parseInt(text, 10) : null;

  const exact = id === null ? undefined : tasks.find((t) => t.id === id);
  const byTitle = tasks.filter((t) => t !== exact && t.title.toLowerCase().includes(needle));
  return exact ? [exact, ...byTitle] : byTitle;
}

/** True when the query has something to search for (not empty, not a lone "#"). */
export function isSearchQuery(query: string): boolean {
  return searchTasks([], query) !== null;
}
