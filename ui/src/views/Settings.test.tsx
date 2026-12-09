import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import Settings from "./Settings";

vi.mock("../api", () => ({
  getSettings: vi.fn(),
  setSettings: vi.fn(),
  listTokens: vi.fn(),
  createToken: vi.fn(),
  revokeToken: vi.fn(),
  deleteToken: vi.fn(),
  testNotification: vi.fn(),
}));
const mocked = vi.mocked(api);

const tok = { id: 1, name: "claude", created_at: "2026-11-28T10:00:00Z", last_used_at: null, revoked: false };

beforeEach(() => {
  vi.resetAllMocks();
  vi.restoreAllMocks();
  // Like Tauri's macOS webview: confirm() never shows and answers "Cancel".
  vi.spyOn(window, "confirm").mockReturnValue(false);
  mocked.getSettings.mockResolvedValue({ mcp_port: 47821, launch_at_login: true, pr_poll_minutes: 60, branch_owner: "", notification_levels: {} });
  mocked.listTokens.mockResolvedValue([]);
});

describe("Settings", () => {
  it("settings_no_longer_lists_launchers", async () => {
    const onOpenProjects = vi.fn();
    render(<Settings version={0} onChanged={() => {}} onOpenProjects={onOpenProjects} />);
    await screen.findByTestId("snippet");
    expect(screen.queryByRole("button", { name: "Add launcher" })).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Launchers" })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Launchers moved to Projects" }));
    expect(onOpenProjects).toHaveBeenCalled();
  });

  it("token_plaintext_shown_once_then_hidden_after_close", async () => {
    const user = userEvent.setup();
    mocked.createToken.mockResolvedValue({ token: tok, plaintext: "secret-plaintext-123" });
    render(<Settings version={0} onChanged={() => {}} />);
    await user.type(await screen.findByLabelText("Token name"), "claude");
    await user.click(screen.getByRole("button", { name: "Create token" }));
    expect(await screen.findByText("secret-plaintext-123")).toBeInTheDocument();
    expect(screen.getByTestId("snippet").textContent).toContain("Bearer secret-plaintext-123");
    await user.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.queryByText("secret-plaintext-123")).not.toBeInTheDocument();
    expect(screen.getByTestId("snippet").textContent).toContain('Bearer <token>"');
    expect(document.body.textContent).not.toContain("secret-plaintext-123");
  });

  it("macos_note_renders_dev_command_as_code", async () => {
    render(<Settings version={0} onChanged={() => {}} />);
    await screen.findByTestId("snippet");
    expect(screen.getByText("pnpm tauri dev").tagName).toBe("CODE");
    expect(document.body.textContent).not.toContain("`");
  });

  it("snippet_uses_current_port", async () => {
    render(<Settings version={0} onChanged={() => {}} />);
    const snippet = await screen.findByTestId("snippet");
    expect(snippet.textContent).toBe(
      'claude mcp add --transport http auto-dotic http://127.0.0.1:47821/mcp --header "Authorization: Bearer <token>"',
    );
  });

  it("snippet_follows_saved_port_not_typed_port", async () => {
    const user = userEvent.setup();
    mocked.setSettings.mockResolvedValue();
    render(<Settings version={0} onChanged={() => {}} />);
    const port = await screen.findByLabelText("MCP port");
    await user.clear(port);
    await user.type(port, "50000");
    expect(screen.getByTestId("snippet").textContent).toContain(":47821/");
    await user.click(screen.getByRole("button", { name: "Save port" }));
    await waitFor(() => expect(mocked.setSettings).toHaveBeenCalledWith({ mcp_port: 50000, launch_at_login: true, pr_poll_minutes: 60, branch_owner: "", notification_levels: {} }));
    await waitFor(() => expect(screen.getByTestId("snippet").textContent).toContain(":50000/"));
  });

  it("port_save_error_is_shown", async () => {
    const user = userEvent.setup();
    mocked.setSettings.mockRejectedValue("port 80 is in use");
    render(<Settings version={0} onChanged={() => {}} />);
    await user.click(await screen.findByRole("button", { name: "Save port" }));
    expect(await screen.findByText(/in use/)).toBeInTheDocument();
  });

  it("launch_at_login_toggle_saves", async () => {
    const user = userEvent.setup();
    mocked.setSettings.mockResolvedValue();
    render(<Settings version={0} onChanged={() => {}} />);
    await user.click(await screen.findByLabelText("Launch at login"));
    await waitFor(() => expect(mocked.setSettings).toHaveBeenCalledWith({ mcp_port: 47821, launch_at_login: false, pr_poll_minutes: 60, branch_owner: "", notification_levels: {} }));
  });

  it("lists_tokens_and_revokes", async () => {
    const user = userEvent.setup();
    mocked.listTokens.mockResolvedValue([tok]);
    mocked.revokeToken.mockResolvedValue();
    render(<Settings version={0} onChanged={() => {}} />);
    expect(await screen.findByText("claude")).toBeInTheDocument();
    expect(screen.getByText(/never used/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Revoke" }));
    await waitFor(() => expect(mocked.revokeToken).toHaveBeenCalledWith(1));
  });

  it("revoked_token_can_be_deleted_after_confirm", async () => {
    const user = userEvent.setup();
    mocked.listTokens.mockResolvedValue([{ ...tok, revoked: true }]);
    mocked.deleteToken.mockResolvedValue();
    render(<Settings version={0} onChanged={() => {}} />);
    expect(await screen.findByText("claude")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Revoke" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Delete" }));
    expect(mocked.deleteToken).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Yes, delete" }));
    await waitFor(() => expect(mocked.deleteToken).toHaveBeenCalledWith(1));
  });

  it("delete_not_offered_for_active_token_and_cancel_keeps_it", async () => {
    const user = userEvent.setup();
    mocked.listTokens.mockResolvedValue([tok, { ...tok, id: 2, name: "old", revoked: true }]);
    render(<Settings version={0} onChanged={() => {}} />);
    expect(await screen.findByText("old")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Delete" })).toHaveLength(1);
    await user.click(screen.getByRole("button", { name: "Delete" }));
    await user.click(screen.getByRole("button", { name: "Keep" }));
    expect(mocked.deleteToken).not.toHaveBeenCalled();
  });

  it("test_buttons_send_level", async () => {
    const user = userEvent.setup();
    mocked.testNotification.mockResolvedValue();
    render(<Settings version={0} onChanged={() => {}} />);
    await user.click(await screen.findByRole("button", { name: "Test Urgent" }));
    await waitFor(() => expect(mocked.testNotification).toHaveBeenCalledWith("urgent"));
    await user.click(screen.getByRole("button", { name: "Test Normal" }));
    await waitFor(() => expect(mocked.testNotification).toHaveBeenCalledWith("normal"));
  });

  it("saving_includes_notification_levels", async () => {
    const user = userEvent.setup();
    mocked.setSettings.mockResolvedValue();
    render(<Settings version={0} onChanged={() => {}} />);
    await user.selectOptions(await screen.findByRole("combobox", { name: "Reminder" }), "quiet");
    await waitFor(() => expect(mocked.setSettings).toHaveBeenCalledWith({
      mcp_port: 47821, launch_at_login: true, pr_poll_minutes: 60, branch_owner: "",
      notification_levels: { reminder: "quiet" },
    }));
  });

  it("settings_pr_poll_bounds", async () => {
    const user = userEvent.setup();
    mocked.setSettings.mockResolvedValue();
    render(<Settings version={0} onChanged={() => {}} />);
    const input = await screen.findByLabelText("Check GitHub PRs every");
    expect(input).toHaveValue("60");
    const save = screen.getByRole("button", { name: "Save interval" });
    for (const bad of ["4", "1441", "abc", ""]) {
      await user.clear(input);
      if (bad) await user.type(input, bad);
      expect(save).toBeDisabled();
    }
    expect(mocked.setSettings).not.toHaveBeenCalled();
    await user.clear(input);
    await user.type(input, "5");
    await user.click(save);
    await waitFor(() => expect(mocked.setSettings).toHaveBeenCalledWith({ mcp_port: 47821, launch_at_login: true, pr_poll_minutes: 5, branch_owner: "", notification_levels: {} }));
    await user.clear(input);
    await user.type(input, "1440");
    expect(save).toBeEnabled();
  });

  it("branch_prefix_shows_a_live_example_and_saves", async () => {
    const user = userEvent.setup();
    mocked.setSettings.mockResolvedValue();
    render(<Settings version={0} onChanged={() => {}} />);
    const input = await screen.findByLabelText("Branch prefix");
    await user.type(input, "mbarrionuevo");
    expect(screen.getByText("mbarrionuevo/pds-1_fix-login-error")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save prefix" }));
    await waitFor(() => expect(mocked.setSettings).toHaveBeenCalledWith({
      mcp_port: 47821, launch_at_login: true, pr_poll_minutes: 60, branch_owner: "mbarrionuevo", notification_levels: {},
    }));
  });

  it("invalid_branch_prefix_shows_an_error_and_disables_save", async () => {
    const user = userEvent.setup();
    render(<Settings version={0} onChanged={() => {}} />);
    await user.type(await screen.findByLabelText("Branch prefix"), "Bad Owner");
    expect(screen.getByText(/lowercase letters, digits/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save prefix" })).toBeDisabled();
    expect(screen.queryByText(/Bad Owner\//)).not.toBeInTheDocument();
  });

  it("branch_prefix_git_would_reject_is_refused", async () => {
    const user = userEvent.setup();
    render(<Settings version={0} onChanged={() => {}} />);
    await user.type(await screen.findByLabelText("Branch prefix"), "mb.lock");
    expect(screen.getByText(/can't contain "\.\."/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save prefix" })).toBeDisabled();
  });
});
