import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AutoEmpty, tightened } from "../AutoEmpty";
import { callsTo, json, stubChatServer } from "@/test/chatServer";
import { answerConfirm, findConfirm } from "@/test/confirm";
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";
import type { AutoEmptyPreviewFolder, AutoEmptySettings } from "@/types/autoEmpty";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const OFF: AutoEmptySettings = { trash_days: null, junk_days: null, last_run_at: null, last_result: [] };

const folder = (kind: "trash" | "junk", days: number, count: number, extra: Partial<AutoEmptyPreviewFolder> = {}): AutoEmptyPreviewFolder => ({
  kind,
  days,
  folder: kind === "trash" ? "Trash" : "Junk",
  status: "ok",
  count,
  by: "saved",
  error: null,
  cutoff: `cut-${kind}-${days}`,
  ...extra,
});

function setup(start: AutoEmptySettings, previews: Record<string, AutoEmptyPreviewFolder[]> = {}) {
  let state = { ...start };
  const routes: Record<string, (body: unknown) => Response> = {
    "GET /settings/auto-empty": () => json(200, state),
    "PUT /settings/auto-empty": (body) => {
      state = { ...state, ...(body as Partial<AutoEmptySettings>) };
      return json(200, state);
    },
  };
  for (const [query, folders] of Object.entries(previews)) {
    routes[`GET /settings/auto-empty/preview?${query}`] = () => json(200, { folders });
  }
  const fetchMock = stubChatServer(routes);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <AutoEmpty />
    </QueryClientProvider>,
  );
  return { fetchMock };
}

const previewCalls = (fetchMock: ReturnType<typeof vi.fn>) =>
  fetchMock.mock.calls.filter(([input]) => String(input).includes("/settings/auto-empty/preview"));

const choose = async (label: "Trash" | "Junk", value: string) => {
  fireEvent.change(await screen.findByLabelText(label), { target: { value } });
};

afterEach(() => vi.unstubAllGlobals());

describe("tightened", () => {
  it("is turning on or shortening only", () => {
    expect(tightened(null, 7)).toBe(true);
    expect(tightened(30, 7)).toBe(true);
    expect(tightened(7, 30)).toBe(false);
    expect(tightened(7, null)).toBe(false);
    expect(tightened(null, null)).toBe(false);
  });
});

describe("AutoEmpty", () => {
  it("is off for both folders until turned on", async () => {
    const { fetchMock } = setup(OFF);
    expect(((await screen.findByLabelText("Trash")) as HTMLSelectElement).value).toBe("");
    expect((screen.getByLabelText("Junk") as HTMLSelectElement).value).toBe("");
    expect(screen.getByText("Empty Trash and Junk automatically")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
    expect(previewCalls(fetchMock)).toHaveLength(0);
  });

  it("shows zero for a folder turned on and saves without asking", async () => {
    const { fetchMock } = setup(OFF, { "trash_days=7": [folder("trash", 7, 0)] });
    await choose("Trash", "7");
    expect(await screen.findByText("Trash: no messages are old enough to be deleted now")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(callsTo(fetchMock, "PUT", "/settings/auto-empty")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "PUT", "/settings/auto-empty")[0][1]?.body))).toEqual({
      trash_days: 7,
      junk_days: null,
      was: { trash_days: null, junk_days: null },
      previewed: { trash: "cut-trash-7" },
    });
    expect(document.querySelector('[role="alertdialog"]')).toBeNull();
  });

  it("counts each folder turned on separately and asks before deleting; Cancel keeps the old settings", async () => {
    const { fetchMock } = setup(OFF, {
      "trash_days=7&junk_days=30": [folder("trash", 7, 12), folder("junk", 30, 0, { by: "date" })],
    });
    await choose("Trash", "7");
    await choose("Junk", "30");
    expect(await screen.findByText("Trash: 12 messages would be deleted for good now")).toBeTruthy();
    expect(screen.getByText("Junk: no messages are old enough to be deleted now")).toBeTruthy();
    expect(screen.getByText(/Junk: this mail server does not record when a message was put there/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    const dialog = await findConfirm();
    expect(within(dialog).getByText("Trash: 12 messages would be deleted for good now")).toBeTruthy();
    expect(within(dialog).getByText("Junk: no messages are old enough to be deleted now")).toBeTruthy();
    const text = await answerConfirm("Cancel");
    expect(text).toBe("Saving deletes these messages for good right away. They cannot be restored.");
    expect(callsTo(fetchMock, "PUT", "/settings/auto-empty")).toHaveLength(0);
    await waitFor(() => expect((screen.getByLabelText("Trash") as HTMLSelectElement).value).toBe(""));
    expect((screen.getByLabelText("Junk") as HTMLSelectElement).value).toBe("");

    await choose("Trash", "7");
    await choose("Junk", "30");
    await screen.findByText("Trash: 12 messages would be deleted for good now");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await answerConfirm("Save and delete");
    await waitFor(() => expect(callsTo(fetchMock, "PUT", "/settings/auto-empty")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "PUT", "/settings/auto-empty")[0][1]?.body))).toEqual({
      trash_days: 7,
      junk_days: 30,
      was: { trash_days: null, junk_days: null },
      previewed: { trash: "cut-trash-7", junk: "cut-junk-30" },
    });
  });

  it("asks in a destructive alert dialog that starts on Cancel; Escape cancels and focus goes back to the periods", async () => {
    const { fetchMock } = setup(OFF, { "trash_days=7": [folder("trash", 7, 5)] });
    await choose("Trash", "7");
    await screen.findByText("Trash: 5 messages would be deleted for good now");
    const save = screen.getByRole("button", { name: "Save" });
    save.focus();
    fireEvent.click(save);
    const dialog = await screen.findByRole("alertdialog", { name: "Delete old messages for good?" });
    await waitFor(() => expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Cancel" })));
    expectModalDialog(dialog, { name: "Delete old messages for good?", role: "alertdialog" });
    expect(within(dialog).getByRole("button", { name: "Save and delete" }).hasAttribute("data-destructive")).toBe(true);
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await act(async () => {
      fireEvent.keyDown(document.activeElement ?? dialog, { key: "Escape" });
    });
    await waitFor(() => expect(dialog.isConnected).toBe(false));
    // Cancelled: nothing saved, the old setting back, and Save (which opened it) gone with the change.
    expect(callsTo(fetchMock, "PUT", "/settings/auto-empty")).toHaveLength(0);
    expect((screen.getByLabelText("Trash") as HTMLSelectElement).value).toBe("");
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("Trash")));
  });

  it("shows the stored settings again when they were changed in another window", async () => {
    let stored: AutoEmptySettings = { ...OFF, trash_days: 7 };
    const fetchMock = stubChatServer({
      "GET /settings/auto-empty": () => json(200, stored),
      "PUT /settings/auto-empty": () => {
        stored = { ...OFF };
        return json(409, { error: { code: "AUTO_EMPTY_CHANGED", message: "changed", status: 409 } });
      },
    });
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <AutoEmpty />
      </QueryClientProvider>,
    );
    await waitFor(() => expect((screen.getByLabelText("Trash") as HTMLSelectElement).value).toBe("7"));
    await choose("Junk", "");
    await choose("Trash", "30");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(callsTo(fetchMock, "PUT", "/settings/auto-empty")).toHaveLength(1));
    // Turned off elsewhere: the page shows that, not the stale 7 or the draft.
    await waitFor(() => expect((screen.getByLabelText("Trash") as HTMLSelectElement).value).toBe(""));
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });

  it("needs no preview to lengthen a period or turn a folder off", async () => {
    const { fetchMock } = setup({ ...OFF, trash_days: 7, junk_days: 14 });
    await waitFor(() => expect((screen.getByLabelText("Trash") as HTMLSelectElement).value).toBe("7"));
    await choose("Trash", "30");
    await choose("Junk", "");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(callsTo(fetchMock, "PUT", "/settings/auto-empty")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "PUT", "/settings/auto-empty")[0][1]?.body))).toEqual({ trash_days: 30, junk_days: null, was: { trash_days: 7, junk_days: 14 }, previewed: {} });
    expect(previewCalls(fetchMock)).toHaveLength(0);
    expect(document.querySelector('[role="alertdialog"]')).toBeNull();
  });

  it("previews only the folder shortened, and says when a folder is missing", async () => {
    const { fetchMock } = setup({ ...OFF, trash_days: 30 }, { "junk_days=7": [folder("junk", 7, 0, { folder: null, status: "missing", by: null })] });
    await waitFor(() => expect((screen.getByLabelText("Trash") as HTMLSelectElement).value).toBe("30"));
    await choose("Trash", "60");
    await choose("Junk", "7");
    expect(await screen.findByText("Junk: no such folder was found, so it is skipped (never another folder)")).toBeTruthy();
    expect(previewCalls(fetchMock).map(([input]) => String(input).replace(/^.*\?/, ""))).toEqual(["junk_days=7"]);
  });

  it("shows what the last run did per folder", async () => {
    setup({
      trash_days: 7,
      junk_days: 30,
      last_run_at: Math.floor(Date.now() / 1000) - 60,
      last_result: [
        { kind: "trash", folder: "Trash", status: "ok", removed: 3, by: "saved", error: null },
        { kind: "junk", folder: null, status: "missing", removed: 0, by: null, error: null },
      ],
    });
    const line = await screen.findByTestId("auto-empty-last-run");
    expect(line.textContent).toContain("Trash: 3 deleted");
    expect(line.textContent).toContain("Junk: no folder found");
  });
});
