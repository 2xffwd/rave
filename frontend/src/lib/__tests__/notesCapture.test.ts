import { afterEach, describe, expect, it, vi } from "vitest";
import { callsTo, json, stubChatServer } from "@/test/chatServer";
import { noteFromMail, openMailLink } from "../notesCapture";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() } }));

const note = (over: Record<string, unknown> = {}) => ({ id: "note00000001", title: "T", body: "", etag: "e1", attachments: [], ...over });

afterEach(() => {
  vi.unstubAllGlobals();
  window.location.hash = "";
});

describe("notes from the rest of Rave", () => {
  it("asks the server to save a mail, in the user's words and time zone", async () => {
    const fetchMock = stubChatServer({ "POST /notebook/from-mail": () => json(201, note()) });
    await noteFromMail("f1", 7, "target000001");
    const [call] = callsTo(fetchMock, "POST", "/notebook/from-mail");
    const body = JSON.parse(String((call[1] as RequestInit).body));
    expect(body).toMatchObject({ folder_id: "f1", uid: 7, note_id: "target000001", attachments: true, utc_offset: -new Date().getTimezoneOffset() || 0 });
    expect(body.labels).toEqual({ from: "From", date: "Date", open: "Open the email", untitled: "(no subject)", inbox: "Inbox" });
  });

  it("opens the mail a note links to, or says it is gone", async () => {
    const { toast } = await import("sonner");
    stubChatServer({
      "POST /notebook/mail-link": (b) =>
        (b as { link: string }).link === "mid:here@example.com"
          ? json(200, { folder: "Archive/2026", folder_id: "x", uid: 12 })
          : json(404, { error: { code: "NOTEBOOK_MAIL_GONE", message: "gone", status: 404 } }),
    });
    await openMailLink("mid:here@example.com");
    expect(window.location.hash).toBe("#/mail/Archive%2F2026/12");
    await openMailLink("mid:gone@example.com");
    expect(toast.error).toHaveBeenCalledWith("The email is no longer there");
  });
});
