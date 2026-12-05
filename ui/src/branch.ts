// Mirrors crates/dotic-core/src/branch.rs, for the placeholder preview and
// the owner check only. The backend stays the authority.

const MAX_SLUG = 50;

/** Owner characters: `[a-z0-9][a-z0-9._-]*`, with no `..` and no trailing `.` or `.lock` (git refuses those). */
export const validOwner = (s: string): boolean =>
  /^[a-z0-9][a-z0-9._-]*$/.test(s) && !s.includes("..") && !s.endsWith(".") && !s.endsWith(".lock");

// Letters NFD can't decompose that the core's transliteration maps to ASCII.
const SPECIAL: Record<string, string> = {
  ß: "ss", æ: "ae", Æ: "AE", œ: "oe", Œ: "OE", ø: "o", Ø: "O", đ: "d", Đ: "D", ł: "l", Ł: "L", ð: "d", Ð: "D", þ: "th", Þ: "TH",
};

/** Latin-script letters (Basic Latin to Latin Extended-B, Latin Extended Additional). */
function isLatin(code: number): boolean {
  return code < 0x250 || (code >= 0x1e00 && code <= 0x1eff);
}

const asciiFold = (s: string) => s.replace(/[a-z]/g, (c) => c.toUpperCase());

/** Only Latin letters and digits are transliterated; other scripts, symbols and emoji separate words. */
function toAscii(text: string): string {
  let out = "";
  for (const c of text) {
    const code = c.codePointAt(0)!;
    if (code < 0x80) {
      out += c;
    } else if (/[\p{L}\p{N}]/u.test(c) && isLatin(code)) {
      const folded = SPECIAL[c] ?? c.normalize("NFD").replace(/[̀-ͯ]/g, "");
      out += /^[\x00-\x7f]*$/.test(folded) ? folded : " ";
    } else {
      out += " ";
    }
  }
  return out;
}

function slugUncut(title: string, ticket: string | null): string {
  let rest = title.trim();
  if (ticket && rest.length >= ticket.length) {
    const head = rest.slice(0, ticket.length);
    const tail = rest.slice(ticket.length);
    const sepOk = tail === "" || /^[:\-\s]/.test(tail);
    if (asciiFold(head) === asciiFold(ticket) && sepOk) rest = tail.replace(/^[:\-\s]+/, "");
  }
  return toAscii(rest)
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

/** Lowercase ASCII slug of at most 50 characters; may be empty. */
export function slug(title: string, ticket: string | null = null): string {
  const full = slugUncut(title, ticket);
  if (full.length <= MAX_SLUG) return full;
  if (full[MAX_SLUG] === "-") return full.slice(0, MAX_SLUG).replace(/-+$/, "");
  const i = full.slice(0, MAX_SLUG).lastIndexOf("-");
  return i >= 0 ? full.slice(0, i).replace(/-+$/, "") : full.slice(0, MAX_SLUG);
}

/** `<owner>/<ticket>_<slug>` (ticket lowercased) or `<owner>/<slug>`; an empty slug becomes `task-<id>`. */
export function generate(owner: string, ticket: string | null, title: string, id: number): string {
  const s = slug(title, ticket) || `task-${id}`;
  return ticket ? `${owner}/${ticket.toLowerCase()}_${s}` : `${owner}/${s}`;
}
