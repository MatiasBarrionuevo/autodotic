/** Search across all tasks by title or #id. Esc or × clears it. */
export default function SearchBox({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  return (
    <div className="search-box">
      <input
        type="search"
        aria-label="Search tasks"
        placeholder="Search title or #id…"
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
    </div>
  );
}
