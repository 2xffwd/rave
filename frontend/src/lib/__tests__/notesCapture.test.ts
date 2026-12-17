import { afterEach, describe, expect, it, vi } from "vitest";
import { callsTo, json, notFound, stubChatServer } from "@/test/chatServer";
import { noteFromMail, openMailLink, saveShareAsNote, sharedNoteBody, sharedNoteTitle } from "../notesCapture";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() } }));

const note = (over: Record<string, unknown> = {}) => ({ id: "note00000001", title: "T", body: "", etag: "e1", attachments: [], ...over });

/** As stubChatServer, for uploads too: a body that is not JSON (a file) reaches the handler as it is. */
function stubServer(routes: Record<string, (body: unknown) => Response>) {
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input).replace(/^.*\/api/, "");
    const raw = init?.body;
    const body = typeof raw === "string" ? JSON.parse(raw) : raw;
    return routes[`${init?.method ?? "GET"} ${path}`]?.(body) ?? notFound();
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

afterEach(() => {
  vi.unstubAllGlobals();
  window.location.hash = "";
});

describe("notes from the rest of Rave", () => {
  it("names and writes a share as a note", () => {
    expect(sharedNoteTitle({ title: " Article ", text: "x", url: "" })).toBe("Article");
    expect(sharedNoteTitle({ title: "", text: "First line\nsecond", url: "https://example.com" })).toBe("First line");
    expect(sharedNoteTitle({ title: "", text: "", url: "https://example.com/a" })).toBe("https://example.com/a");
    expect(sharedNoteTitle({ title: "", text: "", url: "" })).toBe("Shared");
    expect(sharedNoteTitle({ title: "x".repeat(200), text: "", url: "" })).toHaveLength(120);
    expect(sharedNoteBody({ text: "Read this", url: "https://example.com/a" })).toBe("Read this\n\nhttps://example.com/a");
    expect(sharedNoteBody({ text: "see https://example.com/a", url: "https://example.com/a" })).toBe("see https://example.com/a");
  });

  it("asks the server to save a mail, in the user's words and time zone", async () => {
    const fetchMock = stubChatServer({ "POST /notebook/from-mail": () => json(201, note()) });
    await noteFromMail("f1", 7, "target000001");
    const [call] = callsTo(fetchMock, "POST", "/notebook/from-mail");
    const body = JSON.parse(String((call[1] as RequestInit).body));
    expect(body).toMatchObject({ folder_id: "f1", uid: 7, note_id: "target000001", attachments: true, utc_offset: -new Date().getTimezoneOffset() || 0 });
    expect(body.labels).toEqual({ from: "From", date: "Date", open: "Open the email", untitled: "(no subject)", inbox: "Inbox" });
  });

  it("keeps a share in the Inbox with its files", async () => {
    let patched: unknown = null;
    const fetchMock = stubServer({
      "POST /notebook/inbox?name=Inbox": () => json(200, note({ id: "inbox0000001", title: "Inbox" })),
      "POST /notebook/notes": (b) => json(201, note({ title: (b as { title: string }).title, body: (b as { body: string }).body })),
      "POST /notebook/notes/note00000001/attachments?name=photo.jpg": () => json(201, { id: "att000000001", name: "photo.jpg", mime: "image/jpeg", size: 1 }),
      "POST /notebook/notes/note00000001/attachments?name=a_b.pdf": () => json(201, { id: "att000000002", name: "a_b.pdf", mime: "application/pdf", size: 1 }),
      "PATCH /notebook/notes/note00000001": (b) => {
        patched = b;
        return json(200, note({ body: (b as { body: string }).body }));
      },
    });
    const files = [new File(["x"], "photo.jpg", { type: "image/jpeg" }), new File(["x"], "a_b.pdf", { type: "application/pdf" })];
    const n = await saveShareAsNote({ title: "", text: "Look", url: "https://example.com/a", files });
    const [create] = callsTo(fetchMock, "POST", "/notebook/notes");
    expect(JSON.parse(String((create[1] as RequestInit).body))).toEqual({ parent_id: "inbox0000001", title: "Look", body: "Look\n\nhttps://example.com/a" });
    expect(patched).toEqual({ body: "Look\n\nhttps://example.com/a\n\n![photo.jpg](attachment:att000000001)\n\n[a\\_b.pdf](attachment:att000000002)" });
    const [patch] = callsTo(fetchMock, "PATCH", "/notebook/notes/note00000001");
    expect((patch[1] as RequestInit).headers).toMatchObject({ "If-Match": '"e1"' });
    expect(n.body).toContain("attachment:att000000002");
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
