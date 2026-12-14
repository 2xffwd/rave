import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import type { TaskList } from "@/types/task";
import { MakeTaskDialog } from "../MakeTaskDialog";
import { DetachChoice } from "../DetachChoice";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: vi.fn(), apiPatch: vi.fn(), apiDelete: vi.fn() }));
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), toast) }));

const all = { priority: true, due_time: true, reminders: true };
const lists: TaskList[] = [
  { id: 1, name: "Tasks", color: "blue", kind: "local", account_id: null, account: null, can_write: true, open: 0, detached: false, features: all, view: "list" },
  { id: 2, name: "Work", color: "green", kind: "caldav", account_id: 5, account: "Office", can_write: true, open: 0, detached: false, features: all, view: "list" },
  { id: 3, name: "Shared", color: "red", kind: "caldav", account_id: 5, account: "Office", can_write: false, open: 0, detached: false, features: all, view: "list" },
];

function setup() {
  api.get.mockResolvedValue({ lists });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(["folders"], { folders: [{ id: "enc-inbox", name: "INBOX" }] });
  return renderWithIntl(
    <QueryClientProvider client={client}>
      <MakeTaskDialog />
    </QueryClientProvider>,
  );
}

describe("Make task from an email", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    act(() => useUiStore.setState({ makeTaskFor: null }));
  });

  it("is closed until a message asks for it", () => {
    setup();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("is prefilled with the subject, offers writable lists and links back to the mail", async () => {
    api.post.mockResolvedValue({ id: "t1", list_id: 2 });
    setup();
    act(() => useUiStore.getState().setMakeTaskFor({ folder: "INBOX", uid: 42, subject: " Invoice 1234 " }));
    const dialog = await screen.findByRole("dialog");
    expect((screen.getByLabelText("Title") as HTMLInputElement).value).toBe("Invoice 1234");
    const select = (await screen.findByLabelText("List")) as HTMLSelectElement;
    await waitFor(() => expect(select.options.length).toBe(2));
    expect(select.value).toBe("1");
    fireEvent.change(select, { target: { value: "2" } });
    fireEvent.change(screen.getByLabelText("Due"), { target: { value: "2027-02-01" } });
    fireEvent.submit(dialog.querySelector("form")!);
    await waitFor(() =>
      expect(api.post).toHaveBeenCalledWith("/tasks", {
        list_id: 2,
        title: "Invoice 1234",
        due: "2027-02-01",
        due_all_day: true,
        mail: { folder_id: "enc-inbox", uid: 42 },
      }),
    );
    await waitFor(() => expect(useUiStore.getState().makeTaskFor).toBeNull());
    expect(toast.success).toHaveBeenCalled();
    // The list chosen is the next one's default.
    expect(localStorage.getItem("rave-last-task-list")).toBe("2");
  });

  it("is a modal dialog that starts on the title, keeps focus in and passes axe", async () => {
    setup();
    act(() => useUiStore.getState().setMakeTaskFor({ folder: "INBOX", uid: 1, subject: "Hi" }));
    const dialog = await screen.findByRole("dialog", { name: "Make task" });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("Title")));
    expectModalDialog(dialog, { name: "Make task" });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog);
    expect(useUiStore.getState().makeTaskFor).toBeNull();
  });

  it("Escape closes it", async () => {
    setup();
    act(() => useUiStore.getState().setMakeTaskFor({ folder: "INBOX", uid: 1, subject: "Hi" }));
    await screen.findByRole("dialog");
    fireEvent.keyDown(document, { key: "Escape" });
    expect(useUiStore.getState().makeTaskFor).toBeNull();
  });
});

describe("DetachChoice", () => {
  it("defaults to keeping the tasks in Rave", () => {
    const onConfirm = vi.fn();
    renderWithIntl(<DetachChoice message="Stop syncing?" confirmLabel="Stop syncing" onConfirm={onConfirm} onCancel={() => {}} />);
    const keep = screen.getByRole("radio", { name: /Keep the tasks in Rave/ }) as HTMLInputElement;
    expect(keep.checked).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Stop syncing" }));
    expect(onConfirm).toHaveBeenLastCalledWith(true);
    fireEvent.click(screen.getByRole("radio", { name: /Remove them from Rave/ }));
    fireEvent.click(screen.getByRole("button", { name: "Stop syncing" }));
    expect(onConfirm).toHaveBeenLastCalledWith(false);
  });
});
