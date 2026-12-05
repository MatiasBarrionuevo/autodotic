// Makes invisible or direction-changing characters visible wherever a
// command is shown for review, so what the human approves is what runs.

/** Control chars (except \n and \t), DEL, zero-width/direction marks, bidi
 * embeddings/overrides/isolates and the BOM. */
function isHidden(cp: number): boolean {
  return (
    (cp <= 0x1f && cp !== 0x0a && cp !== 0x09) ||
    cp === 0x7f ||
    (cp >= 0x200b && cp <= 0x200f) ||
    (cp >= 0x202a && cp <= 0x202e) ||
    (cp >= 0x2066 && cp <= 0x2069) ||
    cp === 0xfeff
  );
}

export function hasHiddenChars(s: string): boolean {
  for (const ch of s) {
    if (isHidden(ch.codePointAt(0)!)) return true;
  }
  return false;
}

export interface Segment {
  text: string;
  hidden: boolean;
}

const marker = (cp: number) => `⟦U+${cp.toString(16).toUpperCase().padStart(4, "0")}⟧`;

/** Splits `s` into plain runs and one `⟦U+XXXX⟧` marker per hidden char. */
export function visibleSegments(s: string): Segment[] {
  const out: Segment[] = [];
  let plain = "";
  for (const ch of s) {
    const cp = ch.codePointAt(0)!;
    if (isHidden(cp)) {
      if (plain) out.push({ text: plain, hidden: false });
      plain = "";
      out.push({ text: marker(cp), hidden: true });
    } else {
      plain += ch;
    }
  }
  if (plain) out.push({ text: plain, hidden: false });
  return out;
}

export function HiddenCharsWarning({ text, what = "Command" }: { text: string; what?: string }) {
  if (!hasHiddenChars(text)) return null;
  return (
    <p className="warning" role="alert">
      {what} contains hidden characters
    </p>
  );
}

/** A command in a `<pre>` (newlines kept) with hidden chars made visible,
 * plus a warning when there are any. */
export default function CommandText({
  text,
  testId,
  what,
}: {
  text: string;
  testId?: string;
  /** What the text is, for the warning ("Command" by default). */
  what?: string;
}) {
  return (
    <>
      <pre className="mono command" data-testid={testId}>
        {visibleSegments(text).map((seg, i) =>
          seg.hidden ? (
            <mark key={i} className="hidden-char">
              {seg.text}
            </mark>
          ) : (
            seg.text
          ),
        )}
      </pre>
      <HiddenCharsWarning text={text} what={what} />
    </>
  );
}
