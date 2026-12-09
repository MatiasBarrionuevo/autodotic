/** Search across all tasks by title or #id. Esc or × clears it. */
export default function SearchBox({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  return (
    <div className="search-box">
      <svg className="search-icon" viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="7" cy="7" r="4.5" fill="none" stroke="currentColor" strokeWidth="1.6" />
        <path d="M10.5 10.5L14 14" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
      </svg>
      <input
        type="search"
        aria-label="Search tasks"
        placeholder="Search"
        value={value}
        spellCheck={false}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape" && value) {
            e.preventDefault();
            e.stopPropagation();
            onChange("");
          }
        }}
      />
      {value && (
        <button type="button" className="icon clear" aria-label="Clear search" onClick={() => onChange("")}>×</button>
      )}
      {!value && <kbd className="search-kbd" aria-hidden="true">{/mac/i.test(navigator.platform) ? "⌘K" : "Ctrl K"}</kbd>}
    </div>
  );
}
