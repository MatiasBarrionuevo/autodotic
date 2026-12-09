import { useCallback, useEffect, useState } from "react";
import * as api from "../api";
import ConfirmButton from "../components/ConfirmButton";
import NotificationLevels from "../components/NotificationLevels";
import { generate, validOwner } from "../branch";
import { formatDateTime } from "../dates";
import type { Settings as SettingsT, TokenDto } from "../types";

interface Props {
  version: number;
  onChanged: () => void;
  onOpenProjects?: () => void;
}

export default function Settings({ version, onChanged, onOpenProjects }: Props) {
  const [settings, setSettings] = useState<SettingsT | null>(null);
  const [port, setPort] = useState("");
  const [poll, setPoll] = useState("");
  const [owner, setOwner] = useState<string | null>(null);
  const [tokens, setTokens] = useState<TokenDto[]>([]);
  const [name, setName] = useState("");
  // Plaintext lives only here; closing the panel drops it for good.
  const [created, setCreated] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const [s, t] = await Promise.all([api.getSettings(), api.listTokens()]);
      setSettings(s);
      setPort((p) => (p === "" ? String(s.mcp_port) : p));
      setPoll((p) => (p === "" ? String(s.pr_poll_minutes) : p));
      setTokens(t);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load, version]);

  async function save(next: SettingsT) {
    try {
      await api.setSettings(next);
      setSettings(next);
      setError(null);
    } catch (e) {
      // The backend keeps settings saved even if the new port can't be bound.
      setError(String(e));
      await load();
    }
  }

  async function create() {
    if (!name.trim()) return;
    try {
      const r = await api.createToken(name.trim());
      setCreated(r.plaintext);
      setName("");
      setError(null);
      await load();
      onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  if (!settings) return <main className="settings-view">{error && <p className="error">{error}</p>}</main>;

  const pollN = Number(poll);
  const pollOk = poll.trim() !== "" && Number.isInteger(pollN) && pollN >= 5 && pollN <= 1440;
  const ownerValue = owner ?? settings.branch_owner ?? "";
  const ownerOk = ownerValue === "" || validOwner(ownerValue);
  const snippet = `claude mcp add --transport http auto-dotic http://127.0.0.1:${settings.mcp_port}/mcp --header "Authorization: Bearer ${created ?? "<token>"}"`;
  const copy = (text: string) => void navigator.clipboard?.writeText(text);

  return (
    <main className="settings-view">
      <header className="view-head">
        <h2>Settings</h2>
        <p className="view-hint">How the app runs and how agents connect to it.</p>
      </header>
      {error && <p className="error">{error}</p>}
      <label>
        MCP port
        <input value={port} inputMode="numeric" onChange={(e) => setPort(e.target.value)} />
      </label>
      <button onClick={() => void save({ ...settings, mcp_port: Number(port) })}>Save port</button>
      <label>
        <input type="checkbox" checked={settings.launch_at_login}
          onChange={(e) => void save({ ...settings, launch_at_login: e.target.checked })} />
        Launch at login
      </label>

      <div className="inline-field">
        <label htmlFor="pr-poll">Check GitHub PRs every</label>
        <input id="pr-poll" inputMode="numeric" value={poll} onChange={(e) => setPoll(e.target.value)} />
        <span>minutes</span>
        <button disabled={!pollOk} onClick={() => void save({ ...settings, pr_poll_minutes: Number(poll) })}>
          Save interval
        </button>
        {!pollOk && <span className="error">Enter a whole number from 5 to 1440.</span>}
      </div>

      <div className="inline-field">
        <label htmlFor="branch-owner">Branch prefix</label>
        <input id="branch-owner" value={ownerValue} spellCheck={false} placeholder="your-handle"
          onChange={(e) => setOwner(e.target.value)} />
        <button disabled={!ownerOk || ownerValue === settings.branch_owner}
          onClick={() => void save({ ...settings, branch_owner: ownerValue })}>
          Save prefix
        </button>
        {!ownerOk && (
          <span className="error">Use lowercase letters, digits, "." "_" or "-", starting with a letter or digit; it can't contain ".." or end in "." or ".lock".</span>
        )}
      </div>
      {ownerOk && ownerValue !== "" && (
        <p className="muted">Example: <span className="mono">{generate(ownerValue, "PDS-1", "Fix login error", 1)}</span></p>
      )}

      <h3>Notifications</h3>
      <NotificationLevels value={settings.notification_levels ?? {}}
        onChange={(next) => void save({ ...settings, notification_levels: next })} />
      <p>
        {(["urgent", "normal"] as const).map((level) => (
          <button key={level} onClick={async () => {
            try { await api.testNotification(level); } catch (e) { setError(String(e)); }
          }}>{level === "urgent" ? "Test Urgent" : "Test Normal"}</button>
        ))}
      </p>
      <p className="muted">
        Whether pop-ups stay on screen is set in macOS: System Settings → Notifications → AuTo-DoTic (Terminal while running <code>pnpm tauri dev</code>). Alerts stay until dismissed; Banners disappear.
      </p>

      <h3>Agent tokens</h3>
      {created && (
        <div className="token-created" role="status">
          <p>Copy this token now; it will not be shown again.</p>
          <code>{created}</code>{" "}
          <button onClick={() => copy(created)}>Copy</button>
          <button onClick={() => setCreated(null)}>Close</button>
        </div>
      )}
      <form onSubmit={(e) => { e.preventDefault(); void create(); }}>
        <input aria-label="Token name" placeholder="Token name" value={name}
          onChange={(e) => setName(e.target.value)} />
        <button type="submit">Create token</button>
      </form>
      <ul className="tokens">
        {tokens.map((t) => (
          <li key={t.id}>
            <strong>{t.name}</strong>{" "}
            <span className="muted">
              {t.last_used_at ? `last used ${formatDateTime(t.last_used_at)}` : "never used"}
              {t.revoked && " · revoked"}
            </span>
            {!t.revoked && (
              <button onClick={async () => {
                try { await api.revokeToken(t.id); await load(); onChanged(); }
                catch (e) { setError(String(e)); }
              }}>Revoke</button>
            )}
            {t.revoked && (
              <ConfirmButton
                label="Delete"
                question={`Delete token "${t.name}"? Its name becomes available again; history keeps it.`}
                confirmLabel="Yes, delete"
                onConfirm={async () => {
                  try { await api.deleteToken(t.id); await load(); onChanged(); }
                  catch (e) { setError(String(e)); }
                }}
              />
            )}
          </li>
        ))}
      </ul>

      <p className="muted">
        <button className="link" onClick={() => onOpenProjects?.()}>Launchers moved to Projects</button>
      </p>

      <h3>Connect an agent</h3>
      <pre className="mono" data-testid="snippet">{snippet}</pre>
      <button onClick={() => copy(snippet)}>Copy snippet</button>
    </main>
  );
}
