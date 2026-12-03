import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { formatDateTime } from "../dates";
import { mkProposal, mkTask } from "../fixtures";
import ProposalCard from "./ProposalCard";

const task = mkTask({ id: 1, title: "Fix login bug" });

describe("ProposalCard", () => {
  it("renders_changes_and_approve_passes_version", async () => {
    const user = userEvent.setup();
    const onApprove = vi.fn();
    const proposal = mkProposal({
      version: 4,
      changes: {
        title: { base: "Fix login bug", value: "Fix login redirect" },
        notes: { base: "a\nb", value: "a\nc" },
        status: { base: "open", value: "done" },
        tags: { base: ["x"], value: ["x", "y"] },
      },
    });
    render(
      <ProposalCard task={task} proposal={proposal} hasCheck={false}
        onApprove={onApprove} onReject={() => {}} />,
    );
    expect(screen.getByText("Fix login redirect")).toBeInTheDocument();
    expect(screen.getByText("+ c")).toBeInTheDocument();
    expect(screen.getByText("- b")).toBeInTheDocument();
    expect(screen.getByText(/4 changes/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Approve" }));
    expect(onApprove).toHaveBeenCalledWith(proposal.id, 4);
  });

  it("stale_card_has_no_approve", () => {
    render(
      <ProposalCard task={task}
        proposal={mkProposal({ stale_fields: ["title", "due_at", "remind_at"] })}
        hasCheck={false} onApprove={() => {}} onReject={() => {}} />,
    );
    expect(screen.queryByRole("button", { name: "Approve" })).not.toBeInTheDocument();
    expect(screen.getByText("Changed since proposed: title, due, remind")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Reject" })).toBeInTheDocument();
  });

  it("shows_check_stop_hint_for_due_change", () => {
    const due = "2026-12-01T09:00:00.000Z";
    const handoffAt = "2026-12-02T09:00:00.000Z";
    const t = mkTask({
      id: 1, title: "x",
      handoff: { at: handoffAt, launcher_id: 1, state: "scheduled", handed_off_at: null, project: null },
    });
    render(
      <ProposalCard task={t}
        proposal={mkProposal({
          changes: {
            due_at: { base: null, value: due },
            remind_at: { base: null, value: due },
          },
        })}
        hasCheck={true} onApprove={() => {}} onReject={() => {}} />,
    );
    expect(screen.getByText(`Check now stops at ${formatDateTime(due)}`)).toBeInTheDocument();
    expect(screen.getByText(`Reminder fires at ${formatDateTime(due)}`)).toBeInTheDocument();
    expect(
      screen.getByText(`Time hand-off at ${formatDateTime(handoffAt)} is after the new due time`),
    ).toBeInTheDocument();
  });

  it("no_handoff_hint_after_it_fired", () => {
    const t = mkTask({
      id: 1, title: "x",
      handoff: { at: "2026-12-02T09:00:00.000Z", launcher_id: 1, state: "fired", handed_off_at: null, project: null },
    });
    render(
      <ProposalCard task={t}
        proposal={mkProposal({ changes: { due_at: { base: null, value: "2026-12-01T09:00:00.000Z" } } })}
        hasCheck={false} onApprove={() => {}} onReject={() => {}} />,
    );
    expect(screen.queryByText(/Time hand-off/)).not.toBeInTheDocument();
  });

  it("buttons_disabled_while_busy", () => {
    render(
      <ProposalCard task={task} proposal={mkProposal()} hasCheck={false}
        onApprove={() => {}} onReject={() => {}} disabled />,
    );
    expect(screen.getByRole("button", { name: "Approve" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Reject" })).toBeDisabled();
  });

  it("labels_ticket_branch_and_out_of_scope", () => {
    const proposal = mkProposal({
      changes: {
        ticket: { base: null, value: "PDS-1" },
        branch: { base: "me/old", value: "me/PDS-1_new" },
        out_of_scope: { base: "", value: "the billing module" },
      },
    });
    render(<ProposalCard task={task} proposal={proposal} hasCheck={false} onApprove={() => {}} onReject={() => {}} />);
    expect(screen.getByText("Ticket")).toBeInTheDocument();
    expect(screen.getByText("PDS-1")).toBeInTheDocument();
    expect(screen.getByText("Branch")).toBeInTheDocument();
    expect(screen.getByText("me/PDS-1_new")).toBeInTheDocument();
    expect(screen.getByText("Out of scope")).toBeInTheDocument();
    expect(screen.getByText("+ the billing module")).toBeInTheDocument();
  });
});
