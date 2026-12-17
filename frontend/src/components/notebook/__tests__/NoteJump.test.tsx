import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { json, stubNotebookServer, type Call } from "@/test/notebookServer";
import { NoteJumpDialog } from "../NoteJump";

const TITLES = [
  { id: "m2", title: "Meeting notes", parent_id: "w", icon: null },
  { id: "w", title: "Work", parent_id: null, icon: "💼" },
  { id: "m1", title: "Meeting notes", parent_id: "h", icon: null },
  { id: "h", title: "Home", parent_id: null, icon: null },
];

function renderJump(purpose?: "open" | "link") {
  const calls = stubNotebookServer([(c: Call) => (c.method === "GET" && c.path === "/notebook/titles" ? json(200, TITLES) : undefined)]);
  const onOpen = vi.fn();
  const onClose = vi.fn();
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <NoteJumpDialog onOpen={onOpen} onClose={onClose} purpose={purpose} />
    </QueryClientProvider>,
  );
  return { calls, onOpen, onClose };
}

const rows = () => screen.queryAllByTestId("note-jump-item");

describe("Notes → the jump box", () => {
  it("filters as you type and shows each note's path and icon", async () => {
    const { calls } = renderJump();
    await waitFor(() => expect(rows()).toHaveLength(4));
    const input = screen.getByTestId("note-jump-input");
    fireEvent.change(input, { target: { value: "meet" } });
    expect(rows().map((r) => r.textContent)).toEqual(["Meeting notesWork", "Meeting notesHome"]);
    fireEvent.change(input, { target: { value: "work" } });
    expect(rows()[0].querySelector("[data-testid=note-icon]")?.textContent).toBe("💼");
    // One request: typing filters in the browser.
    expect(calls.filter((c) => c.path === "/notebook/titles")).toHaveLength(1);
  });

  it("opens the chosen note with Enter, ↓ moving down; Ctrl+Enter in a new tab", async () => {
    const { onOpen, onClose } = renderJump();
    await waitFor(() => expect(rows()).toHaveLength(4));
    const input = screen.getByTestId("note-jump-input");
    fireEvent.change(input, { target: { value: "meet" } });
    fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(rows()[1].getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onOpen).toHaveBeenLastCalledWith("m1", "here");
    expect(onClose).toHaveBeenCalled();
    fireEvent.keyDown(input, { key: "ArrowUp" });
    fireEvent.keyDown(input, { key: "ArrowUp" });
    fireEvent.keyDown(input, { key: "Enter", ctrlKey: true });
    expect(onOpen).toHaveBeenLastCalledWith("m1", "tab");
  });

  it("opens a clicked note; Ctrl+click in a tab behind", async () => {
    const { onOpen } = renderJump();
    await waitFor(() => expect(rows()).toHaveLength(4));
    fireEvent.click(rows()[3]);
    expect(onOpen).toHaveBeenLastCalledWith("h", "here");
    fireEvent.click(rows()[1], { ctrlKey: true });
    expect(onOpen).toHaveBeenLastCalledWith("w", "background");
  });

  it("says so when nothing matches", async () => {
    renderJump();
    await waitFor(() => expect(rows()).toHaveLength(4));
    fireEvent.change(screen.getByTestId("note-jump-input"), { target: { value: "zzz" } });
    expect(rows()).toHaveLength(0);
    expect(screen.getByTestId("note-jump").textContent).toContain("No note has that title");
  });

  it("picks a note for a link (Ctrl+Enter too, no tabs)", async () => {
    const { onOpen } = renderJump("link");
    await waitFor(() => expect(rows()).toHaveLength(4));
    expect(screen.getByRole("dialog", { name: "Link to a note" })).toBeTruthy();
    fireEvent.keyDown(screen.getByTestId("note-jump-input"), { key: "Enter", ctrlKey: true });
    expect(onOpen).toHaveBeenLastCalledWith("m2", "here");
  });
});
