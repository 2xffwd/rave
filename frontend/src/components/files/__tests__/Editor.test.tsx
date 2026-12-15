import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAuthStore } from "@/stores/useAuthStore";
import { useComposeStore } from "@/stores/useComposeStore";
import { useEditorStore, type EditorSource } from "@/stores/useEditorStore";
import { useUiStore } from "@/stores/useUiStore";
import { resetUploads } from "@/stores/useUploadStore";
import { editorFor } from "@/lib/editors";
import { entry, mailItem, requests, stubFilesServer } from "@/test/filesServer";
import { fakeViewport, resetViewport } from "@/test/viewport";
import { FilesPanel } from "../FilesPanel";
import { EditorHost } from "../EditorFrame";
import { editorUrlAllowed } from "@/hooks/useEditor";

const toasts = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast: toasts }));

const EDITOR = "https://office.example.com";
const DOCX = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

const ITEMS = [
  entry({ id: 3, name: "budget.xlsx", file_type: "sheets", mime: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" }),
  entry({ id: 4, name: "Report.docx", file_type: "docs", mime: DOCX }),
  entry({ id: 5, name: "notes.txt", mime: "text/plain" }),
  entry({ id: 6, name: "scan.pdf", file_type: "pdf", mime: "application/pdf" }),
  entry({ id: 7, name: "Old.doc", file_type: "docs", mime: "application/msword", parent_id: null }),
  entry({ id: 8, name: "Letter.odt", file_type: "docs", mime: "application/vnd.oasis.opendocument.text" }),
  entry({ id: 9, name: "scan.tiff", file_type: "images", mime: "image/tiff" }),
  entry({ id: 10, name: "logo.afdesign", mime: "application/octet-stream" }),
];

function wrap(children: React.ReactNode) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

async function menuItems(name: string): Promise<string[]> {
  fireEvent.pointerDown(screen.getByRole("button", { name: `Actions for ${name}` }), { button: 0, pointerType: "mouse" });
  const menu = await screen.findByRole("menu");
  const items = within(menu).getAllByRole("menuitem").map((i) => i.textContent ?? "");
  fireEvent.keyDown(menu, { key: "Escape" });
  return items;
}

/** The editor open on `source`, with a frame whose messages the test sends and reads. */
async function openEditor(source: EditorSource) {
  const name = source.kind === "file" ? source.file.name : source.filename;
  act(() => useEditorStore.getState().open(source, editorFor(name, false)!, "files"));
  render(wrap(<EditorHost editorUrl={EDITOR} isMobile={false} />));
  const iframe = (await screen.findByTestId("editor-iframe")) as HTMLIFrameElement;
  const win = iframe.contentWindow!;
  const posted = vi.spyOn(win, "postMessage").mockImplementation(() => {});
  /** A message from the bridge. */
  const send = async (data: Record<string, unknown>, origin = EDITOR) => {
    await act(async () => {
      window.dispatchEvent(new MessageEvent("message", { data, origin, source: win }));
    });
  };
  const sent = () => posted.mock.calls.map(([m]) => m as Record<string, unknown>);
  return { iframe, send, sent, posted };
}

const attachment: EditorSource = { kind: "attachment", folderId: "f-inbox", uid: 7, attachmentId: "2", filename: "Offer.docx", contentType: DOCX };

const bytes = (s: string) => new TextEncoder().encode(s).buffer as ArrayBuffer;
const putCalls = (fetchMock: ReturnType<typeof vi.fn>) =>
  fetchMock.mock.calls
    .filter(([, init]) => (init as RequestInit | undefined)?.method === "PUT")
    .map(([input, init]) => ({ url: String(input).replace(/^.*\/api/, ""), ifMatch: new Headers((init as RequestInit).headers).get("If-Match") }));

describe("Edit in Files", () => {
  beforeEach(() => {
    fakeViewport(1280, 800);
    useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
    act(() => useUiStore.setState({ viewMode: "files", filesPlace: null }));
    useEditorStore.setState({ session: null });
    resetUploads();
    localStorage.clear();
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
    resetViewport();
    useEditorStore.setState({ session: null });
  });

  it("is offered for documents, sheets, slides and PDFs when the editors are on", async () => {
    stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    render(wrap(<FilesPanel />));
    await screen.findByText("Report.docx");
    await waitFor(async () => expect(await menuItems("Report.docx")).toContain("Edit"), { timeout: 5000 });
    expect(await menuItems("budget.xlsx")).toEqual(expect.arrayContaining(["Preview", "Edit", "Download"]));
    expect(await menuItems("scan.pdf")).toContain("Edit");
    expect(await menuItems("notes.txt")).not.toContain("Edit");
  });

  it("opens a mail attachment from Mail attachments as a copy", async () => {
    const groups = [
      {
        folder_id: "f-inbox",
        uid: 7,
        subject: "Offer",
        from_name: "Alice",
        from_address: "alice@example.com",
        date: 1765000000,
        account: null,
        tags: [],
        attachments: [mailItem({ attachment_id: "2", filename: "Offer.docx", file_type: "docs", content_type: DOCX }), mailItem({ attachment_id: "3", filename: "data.json", file_type: "other", content_type: "application/json" })],
      },
    ];
    stubFilesServer({ items: ITEMS, groups, editorUrl: EDITOR });
    act(() => useUiStore.setState({ filesPlace: "mail" }));
    render(wrap(<FilesPanel />));
    await screen.findByText("Offer.docx");
    await waitFor(async () => expect(await menuItems("Offer.docx")).toContain("Edit"), { timeout: 5000 });
    expect(await menuItems("data.json")).not.toContain("Edit");
    fireEvent.pointerDown(screen.getByRole("button", { name: "Actions for Offer.docx" }), { button: 0, pointerType: "mouse" });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Edit" }));
    await waitFor(() => expect(useEditorStore.getState().session?.source).toEqual(attachment));
  });

  it("is not offered without OFFICE_EDITOR_URL", async () => {
    stubFilesServer({ items: ITEMS });
    render(wrap(<FilesPanel />));
    await screen.findByText("Report.docx");
    expect(await menuItems("Report.docx")).not.toContain("Edit");
  });

  it("leaves PDFs to the preview on a phone, and asks once about the download", async () => {
    fakeViewport(390, 844);
    stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    render(wrap(<FilesPanel />));
    await screen.findByText("scan.pdf");
    fireEvent.click(screen.getByRole("button", { name: "Actions for scan.pdf" }));
    let sheet = await screen.findByRole("dialog", { name: "Actions for scan.pdf" });
    expect(within(sheet).queryByRole("button", { name: "Edit" })).toBeNull();
    fireEvent.keyDown(sheet, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Actions for scan.pdf" })).toBeNull());

    fireEvent.click(screen.getByRole("button", { name: "Actions for Report.docx" }));
    sheet = await screen.findByRole("dialog", { name: "Actions for Report.docx" });
    await waitFor(() => expect(within(sheet).getByRole("button", { name: "Edit" })).toBeTruthy(), { timeout: 5000 });
    fireEvent.click(within(sheet).getByRole("button", { name: "Edit" }));
    const ask = await screen.findByRole("alertdialog", { name: "Download the editor?" });
    expect(ask.textContent).toContain("WordCraft downloads about 44 MB");
    fireEvent.click(within(ask).getByRole("button", { name: "Open the editor" }));
    await waitFor(() => expect(useEditorStore.getState().session?.editor.app).toBe("wordcraft"));
    expect(localStorage.getItem("rave.editorSizeOk.wordcraft")).toBe("1");
  });

  it("opens the file in the bridge and saves its bytes as a new version with If-Match", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const file = ITEMS[1];
    const { iframe, send, sent } = await openEditor({ kind: "file", file });
    const src = new URL(iframe.src);
    expect(src.origin + src.pathname).toBe(`${EDITOR}/bridge.html`);
    expect(src.searchParams.get("app")).toBe("wordcraft");
    expect(src.searchParams.get("host")).toBe(window.location.origin);
    // Messages from another origin, or not from the frame, are ignored.
    await send({ rave: "ready" }, "https://evil.example.com");
    await act(async () => window.dispatchEvent(new MessageEvent("message", { data: { rave: "ready" }, origin: EDITOR, source: window })));
    expect(sent()).toEqual([]);

    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    const open = sent().find((m) => m.rave === "open")!;
    expect(open.name).toBe("Report.docx");
    expect(open.readOnly).toBe(false);
    expect(new TextDecoder().decode(open.bytes as ArrayBuffer)).toBe("bytes of Report.docx");
    await send({ rave: "loaded" });
    expect(screen.getByTestId("editor-status").textContent).toContain("WordCraft");
    expect(screen.getByText("Beta")).toBeTruthy();
    // A community link the bridge kept closed: a note, nothing else.
    await send({ rave: "blocked", url: "https://discord.gg/artcraft" });
    expect(toasts.info).toHaveBeenCalledWith("Community links are not opened from the editor here.");

    await send({ rave: "dirty", dirty: true });
    expect(screen.getByTestId("editor-status").textContent).toContain("unsaved changes");
    // Ctrl+S asks the editor for the document…
    fireEvent.keyDown(window, { key: "s", ctrlKey: true });
    await waitFor(() => expect(sent().filter((m) => m.rave === "save")).toHaveLength(1));
    // …which comes back and is stored over the version opened.
    await send({ rave: "save", bytes: bytes("edited"), name: "Report.docx" });
    await waitFor(() => expect(putCalls(fetchMock)).toEqual([{ url: "/files/4/content?client=editor", ifMatch: '"e4"' }]));
    await waitFor(() => expect(sent().some((m) => m.rave === "saved")).toBe(true));
    expect(sent().find((m) => m.rave === "saved")!.etag).toBe("e4v41");
    expect(screen.getByTestId("editor-status").textContent).toContain("saved");
    // The next save is based on the new version.
    await send({ rave: "dirty", dirty: true });
    await send({ rave: "save", bytes: bytes("again") });
    await waitFor(() => expect(putCalls(fetchMock)[1]).toEqual({ url: "/files/4/content?client=editor", ifMatch: '"e4v41"' }));
  });

  it("saves unsaved changes every 30 seconds", async () => {
    // The timer starts with the editor; time still passes for waitFor.
    vi.useFakeTimers({ shouldAdvanceTime: true });
    stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[1] });
    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    await send({ rave: "loaded" });
    await act(async () => vi.advanceTimersByTime(31_000));
    expect(sent().filter((m) => m.rave === "save")).toHaveLength(0);
    await send({ rave: "dirty", dirty: true });
    await act(async () => vi.advanceTimersByTime(30_000));
    expect(sent().filter((m) => m.rave === "save")).toHaveLength(1);
  });

  it("keeps a stale save as a conflict version and lets the user choose what is current", async () => {
    const { fetchMock, state } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[1] });
    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    await send({ rave: "loaded" });
    // Saved meanwhile on another device.
    state.items.find((i) => i.id === 4)!.etag = "e4-other";
    await send({ rave: "dirty", dirty: true });
    await send({ rave: "save", bytes: bytes("mine") });
    const banner = await screen.findByTestId("editor-conflict");
    expect(banner.textContent).toContain("kept as a conflict version");
    expect(sent().some((m) => m.rave === "conflict")).toBe(true);
    expect(screen.getByTestId("editor-status").textContent).toContain("conflict");
    // Make mine current: asked for the document again, saved over the current version.
    fireEvent.click(within(banner).getByRole("button", { name: "Make mine current" }));
    await waitFor(() => expect(sent().filter((m) => m.rave === "save")).toHaveLength(1));
    await send({ rave: "save", bytes: bytes("mine") });
    await waitFor(() => expect(putCalls(fetchMock).map((c) => c.ifMatch)).toEqual(['"e4"', '"e4-other"']));
    await waitFor(() => expect(screen.queryByTestId("editor-conflict")).toBeNull());
  });

  it("saves an old .doc as a new .docx beside it, and later saves as versions of that", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[4] });
    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    await send({ rave: "loaded" });
    await send({ rave: "save", bytes: bytes("docx bytes"), name: "Old.docx" });
    await waitFor(() => expect(requests(fetchMock, "POST", "/files")).toHaveLength(1));
    const upload = fetchMock.mock.calls.find(([u, i]) => String(u).includes("/files?") && (i as RequestInit).method === "POST")!;
    expect(String(upload[0])).toContain("client=editor");
    const f = ((upload[1] as RequestInit).body as FormData).get("file") as File;
    expect([f.name, f.type]).toEqual(["Old.docx", DOCX]);
    expect(putCalls(fetchMock)).toEqual([]);
    expect(toasts.success).toHaveBeenCalledWith("Saved as Old.docx, next to the original");
    await send({ rave: "save", bytes: bytes("docx 2"), name: "Old.docx" });
    await waitFor(() => expect(putCalls(fetchMock)).toHaveLength(1));
    expect(putCalls(fetchMock)[0].url).toMatch(/^\/files\/\d+\/content\?client=editor$/);
    expect(putCalls(fetchMock)[0].url).not.toBe("/files/7/content?client=editor");
  });

  it("tells the bridge the format to save in, and saves an .odt as itself", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[5] });
    await send({ rave: "ready", formats: 1 });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    expect(sent().find((m) => m.rave === "open")).toMatchObject({ name: "Letter.odt", readOnly: false, format: "odt" });
    await send({ rave: "loaded" });
    expect(screen.queryByTestId("editor-format-note")).toBeNull();
    await send({ rave: "save", bytes: bytes("odt bytes"), name: "Letter.odt" });
    await waitFor(() => expect(putCalls(fetchMock)).toEqual([{ url: "/files/8/content?client=editor", ifMatch: '"e8"' }]));
    expect(requests(fetchMock, "POST", "/files")).toHaveLength(0);
  });

  it("says before saving when the format changes, and saves a .tiff as a .psd beside it", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[6] });
    await send({ rave: "ready", formats: 1 });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    expect(sent().find((m) => m.rave === "open")).toMatchObject({ format: "psd", readOnly: false });
    await send({ rave: "loaded" });
    expect(screen.getByTestId("editor-format-note").textContent).toContain("saves as scan.psd, next to the original");
    expect(screen.getByTestId("editor-save").getAttribute("title")).toContain("scan.psd");
    await send({ rave: "save", bytes: bytes("8BPS"), name: "scan.psd" });
    await waitFor(() => expect(requests(fetchMock, "POST", "/files")).toHaveLength(1));
    const upload = fetchMock.mock.calls.find(([u, i]) => String(u).includes("/files?") && (i as RequestInit).method === "POST")!;
    const f = ((upload[1] as RequestInit).body as FormData).get("file") as File;
    expect([f.name, f.type]).toEqual(["scan.psd", "image/vnd.adobe.photoshop"]);
    expect(putCalls(fetchMock)).toEqual([]);
    // Later saves are versions of the PSD: no note any more.
    await waitFor(() => expect(screen.queryByTestId("editor-format-note")).toBeNull());
  });

  it("does not open a new format with an older rave-office, which would save it wrongly", async () => {
    stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[6] });
    await send({ rave: "ready" });
    await waitFor(() => expect(screen.getByTestId("editor-status").textContent).toContain("too old to edit .tiff files"));
    expect(sent().some((m) => m.rave === "open")).toBe(false);
  });

  it("opens a format the editor cannot save read-only: no Save, no autosave, nothing stored", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[7] });
    await send({ rave: "ready", formats: 1 });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    const open = sent().find((m) => m.rave === "open")!;
    expect(open.readOnly).toBe(true);
    expect(open.format).toBeUndefined();
    await send({ rave: "loaded" });
    expect(screen.getByTestId("editor-status").textContent).toContain("read only: PhotoCraft cannot save this format");
    expect(screen.queryByTestId("editor-save")).toBeNull();
    expect(screen.queryByRole("button", { name: "Download" })).toBeNull();
    fireEvent.keyDown(window, { key: "s", ctrlKey: true });
    await act(async () => vi.advanceTimersByTime(31_000));
    await send({ rave: "save", bytes: bytes("x"), name: "logo.png" });
    expect(sent().filter((m) => m.rave === "save")).toHaveLength(0);
    expect(putCalls(fetchMock)).toEqual([]);
    expect(requests(fetchMock, "POST", "/files")).toHaveLength(0);
    // Closing asks nothing (PhotoCraft has no unsaved-changes signal, but nothing could be saved).
    fireEvent.click(screen.getByTestId("editor-close"));
    await waitFor(() => expect(useEditorStore.getState().session).toBeNull());
  });

  it("opens every file read-only in the public demo and says so", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR, capabilities: ["files", "demo"] });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[1] });
    await screen.findByTestId("editor-demo-note");
    expect(screen.getByTestId("editor-demo-note").textContent).toContain("nothing you change is saved");
    await send({ rave: "ready", formats: 1 });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    expect(sent().find((m) => m.rave === "open")).toMatchObject({ name: "Report.docx", readOnly: true });
    await send({ rave: "loaded" });
    expect(screen.getByTestId("editor-status").textContent).toContain("read-only demo");
    expect(screen.queryByTestId("editor-save")).toBeNull();
    // Changes, Ctrl+S, the autosave and the app's own Save store nothing.
    await send({ rave: "dirty", dirty: true });
    fireEvent.keyDown(window, { key: "s", ctrlKey: true });
    await act(async () => vi.advanceTimersByTime(31_000));
    await send({ rave: "save", bytes: bytes("edited"), name: "Report.docx" });
    expect(sent().filter((m) => m.rave === "save")).toHaveLength(0);
    expect(putCalls(fetchMock)).toEqual([]);
    expect(requests(fetchMock, "POST", "/files")).toHaveLength(0);
    expect(screen.queryByRole("alertdialog")).toBeNull();
    fireEvent.click(screen.getByTestId("editor-close"));
    await waitFor(() => expect(useEditorStore.getState().session).toBeNull());
  });

  it("opens a mail attachment as a copy whose Save asks: to a new draft", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor(attachment);
    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    expect(new TextDecoder().decode(sent().find((m) => m.rave === "open")!.bytes as ArrayBuffer)).toBe("attachment 2");
    await send({ rave: "loaded" });
    expect(screen.getByTestId("editor-status").textContent).toContain("a copy");
    // The editor's own Save: where to?
    await send({ rave: "save", bytes: bytes("edited offer"), name: "Offer.docx" });
    const ask = await screen.findByRole("alertdialog", { name: "Save the edited copy" });
    expect(within(ask).getByRole("button", { name: "Save to Files" })).toBeTruthy();
    fireEvent.click(within(ask).getByRole("button", { name: "Attach to new draft" }));
    await waitFor(() => expect(fetchMock.mock.calls.some(([u]) => /\/drafts\/[^/]+\/attachments$/.test(String(u)))).toBe(true));
    await waitFor(() => expect(useComposeStore.getState().attachments.map((a) => a.filename)).toEqual(["Offer.docx"]));
    expect(useEditorStore.getState().session).toBeNull();
    expect(putCalls(fetchMock)).toEqual([]);
  });

  it("saves an edited attachment to Files, and later saves are versions of it", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor(attachment);
    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    await send({ rave: "loaded" });
    fireEvent.click(screen.getByTestId("editor-save"));
    await waitFor(() => expect(sent().filter((m) => m.rave === "save")).toHaveLength(1));
    await send({ rave: "save", bytes: bytes("edited offer"), name: "Offer.docx" });
    const ask = await screen.findByRole("alertdialog", { name: "Save the edited copy" });
    fireEvent.click(within(ask).getByRole("button", { name: "Save to Files" }));
    const dialog = await screen.findByTestId("save-edited-dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Save to “My files › Saved from mail”" }));
    // The default folder is made, and the copy uploaded into it.
    await waitFor(() => expect(requests(fetchMock, "POST", "/files/folders")).toEqual([{ url: "/files/folders", body: { name: "Saved from mail" } }]));
    await waitFor(() => expect(requests(fetchMock, "POST", "/files")).toHaveLength(1));
    await waitFor(() => expect(screen.getByTestId("editor-status").textContent).toContain("saved"));
    await send({ rave: "save", bytes: bytes("second"), name: "Offer.docx" });
    await waitFor(() => expect(putCalls(fetchMock)).toHaveLength(1));
  });

  it("saves on close, and asks before closing a copy with changes", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[1] });
    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    await send({ rave: "loaded" });
    await send({ rave: "dirty", dirty: true });
    fireEvent.click(screen.getByTestId("editor-close"));
    await waitFor(() => expect(sent().filter((m) => m.rave === "save")).toHaveLength(1));
    expect(useEditorStore.getState().session).not.toBeNull();
    await send({ rave: "save", bytes: bytes("last") });
    await waitFor(() => expect(useEditorStore.getState().session).toBeNull());
    expect(putCalls(fetchMock)).toHaveLength(1);
  });
  it("frames the bridge sandboxed, without top navigation, and never on Rave's own origin", async () => {
    stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { iframe } = await openEditor({ kind: "file", file: ITEMS[1] });
    const sandbox = (iframe.getAttribute("sandbox") ?? "").split(" ");
    expect(sandbox).toEqual(expect.arrayContaining(["allow-scripts", "allow-same-origin", "allow-downloads", "allow-popups", "allow-modals", "allow-forms"]));
    expect(sandbox.some((t) => t.startsWith("allow-top-navigation"))).toBe(false);
    // The bridge passes local-fonts on to the app (deploy/office/bridge.html): both frames must allow it.
    const allow = (iframe.getAttribute("allow") ?? "").split(";").map((t) => t.trim());
    expect(allow).toEqual(expect.arrayContaining(["clipboard-read", "clipboard-write", "fullscreen", "focus-without-user-activation", "local-fonts"]));
    expect(new URL(iframe.src).searchParams.has("lang")).toBe(false);
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    expect(editorUrlAllowed("https://mail.example.com/editors", "https://mail.example.com")).toBe(false);
    expect(editorUrlAllowed("https://mail.example.com:8443", "https://mail.example.com")).toBe(true);
    expect(editorUrlAllowed("https://office.example.com", "https://mail.example.com")).toBe(true);
    expect(editorUrlAllowed("not a url", "https://mail.example.com")).toBe(false);
    error.mockRestore();
  });

  it("lets autosaves of one session replace each other, and keeps the saves the user asks for", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[1] });
    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    await send({ rave: "loaded" });
    const autosave = async (n: number, body: string) => {
      await send({ rave: "dirty", dirty: true });
      await act(async () => vi.advanceTimersByTime(30_000));
      await waitFor(() => expect(sent().filter((m) => m.rave === "save")).toHaveLength(n));
      await send({ rave: "save", bytes: bytes(body) });
      await waitFor(() => expect(putCalls(fetchMock)).toHaveLength(n));
    };
    await autosave(1, "a");
    await autosave(2, "b");
    // Ctrl+S: in place of the autosave, and kept.
    await send({ rave: "dirty", dirty: true });
    fireEvent.keyDown(window, { key: "s", ctrlKey: true });
    await waitFor(() => expect(sent().filter((m) => m.rave === "save")).toHaveLength(3));
    await send({ rave: "save", bytes: bytes("c") });
    await waitFor(() => expect(putCalls(fetchMock)).toHaveLength(3));
    await autosave(4, "d");
    expect(putCalls(fetchMock)).toEqual([
      { url: "/files/4/content?client=editor", ifMatch: '"e4"' },
      { url: "/files/4/content?client=editor&replace=true", ifMatch: '"e4v41"' },
      { url: "/files/4/content?client=editor&replace=true", ifMatch: '"e4v42"' },
      { url: "/files/4/content?client=editor", ifMatch: '"e4v43"' },
    ]);
  });

  it("saves one at a time, so a second save is no false conflict, and keeps later changes unsaved", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[1] });
    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    await send({ rave: "loaded" });
    await send({ rave: "dirty", dirty: true });
    // The editor's Save twice in a row, and a change while the first is on its way.
    const win = (screen.getByTestId("editor-iframe") as HTMLIFrameElement).contentWindow!;
    await act(async () => {
      window.dispatchEvent(new MessageEvent("message", { data: { rave: "save", bytes: bytes("one") }, origin: EDITOR, source: win }));
      window.dispatchEvent(new MessageEvent("message", { data: { rave: "dirty", dirty: true }, origin: EDITOR, source: win }));
      window.dispatchEvent(new MessageEvent("message", { data: { rave: "save", bytes: bytes("two") }, origin: EDITOR, source: win }));
      window.dispatchEvent(new MessageEvent("message", { data: { rave: "save", bytes: bytes("three") }, origin: EDITOR, source: win }));
    });
    await waitFor(() => expect(putCalls(fetchMock)).toHaveLength(2));
    expect(putCalls(fetchMock).map((c) => c.ifMatch)).toEqual(['"e4"', '"e4v41"']);
    expect(screen.queryByTestId("editor-conflict")).toBeNull();
    // The last bytes went (the waiting ones replaced), and they hold the change.
    const body = fetchMock.mock.calls.filter(([, i]) => (i as RequestInit | undefined)?.method === "PUT")[1][1] as RequestInit;
    expect(await (body.body as Blob).text()).toBe("three");
    await waitFor(() => expect(screen.getByTestId("editor-status").textContent).toContain("saved"));
    // A change after the bytes left stays unsaved.
    await send({ rave: "dirty", dirty: true });
    await send({ rave: "save", bytes: bytes("four") });
    await act(async () => {
      window.dispatchEvent(new MessageEvent("message", { data: { rave: "dirty", dirty: true }, origin: EDITOR, source: win }));
    });
    await waitFor(() => expect(putCalls(fetchMock)).toHaveLength(3));
    await waitFor(() => expect(screen.getByTestId("editor-status").textContent).toContain("unsaved changes"));
  });

  it("asks before closing over changes made after a conflict, and keeps them as another conflict version", async () => {
    const { fetchMock, state } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[1] });
    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    await send({ rave: "loaded" });
    state.items.find((i) => i.id === 4)!.etag = "e4-other";
    await send({ rave: "dirty", dirty: true });
    await send({ rave: "save", bytes: bytes("mine") });
    await screen.findByTestId("editor-conflict");
    // Nothing typed since: closes at once.
    // Typed on: asked.
    await send({ rave: "dirty", dirty: true });
    fireEvent.click(screen.getByTestId("editor-close"));
    const ask = await screen.findByRole("alertdialog", { name: "Unsaved changes" });
    expect(ask.textContent).toContain("after the conflict");
    fireEvent.click(within(ask).getByRole("button", { name: "Keep as conflict version" }));
    await waitFor(() => expect(sent().filter((m) => m.rave === "save")).toHaveLength(1));
    await send({ rave: "save", bytes: bytes("mine, later") });
    await waitFor(() => expect(useEditorStore.getState().session).toBeNull());
    // Both based on the version opened: two conflict versions, nothing overwritten.
    expect(putCalls(fetchMock).map((c) => c.ifMatch)).toEqual(['"e4"', '"e4"']);
  });

  it("closes at once with a conflict and nothing changed since", async () => {
    const { state } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[1] });
    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    await send({ rave: "loaded" });
    state.items.find((i) => i.id === 4)!.etag = "e4-other";
    await send({ rave: "dirty", dirty: true });
    await send({ rave: "save", bytes: bytes("mine") });
    await screen.findByTestId("editor-conflict");
    fireEvent.click(screen.getByTestId("editor-close"));
    await waitFor(() => expect(useEditorStore.getState().session).toBeNull());
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("saves the open document before another file opens in its place", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor({ kind: "file", file: ITEMS[1] });
    render(wrap(<FilesPanel />));
    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    await send({ rave: "loaded" });
    await send({ rave: "dirty", dirty: true });
    await screen.findByText("budget.xlsx");
    await waitFor(async () => expect(await menuItems("budget.xlsx")).toContain("Edit"), { timeout: 5000 });
    fireEvent.pointerDown(screen.getByRole("button", { name: "Actions for budget.xlsx" }), { button: 0, pointerType: "mouse" });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Edit" }));
    // The open one is asked for its document and saved first…
    await waitFor(() => expect(sent().filter((m) => m.rave === "save")).toHaveLength(1));
    expect(useEditorStore.getState().session?.source).toMatchObject({ kind: "file", file: { id: 4 } });
    await send({ rave: "save", bytes: bytes("report, edited") });
    await waitFor(() => expect(putCalls(fetchMock)).toEqual([{ url: "/files/4/content?client=editor", ifMatch: '"e4"' }]));
    // …then the other opens.
    await waitFor(() => expect(useEditorStore.getState().session?.source).toMatchObject({ kind: "file", file: { id: 3 } }));
  });

  it("keeps the open copy when the user cancels opening another file", async () => {
    stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    const { send, sent } = await openEditor(attachment);
    render(wrap(<FilesPanel />));
    await send({ rave: "ready" });
    await waitFor(() => expect(sent().some((m) => m.rave === "open")).toBe(true));
    await send({ rave: "loaded" });
    await send({ rave: "dirty", dirty: true });
    await screen.findByText("budget.xlsx");
    await waitFor(async () => expect(await menuItems("budget.xlsx")).toContain("Edit"), { timeout: 5000 });
    fireEvent.pointerDown(screen.getByRole("button", { name: "Actions for budget.xlsx" }), { button: 0, pointerType: "mouse" });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Edit" }));
    const ask = await screen.findByRole("alertdialog", { name: "Unsaved changes" });
    fireEvent.keyDown(ask, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(useEditorStore.getState().session?.source).toEqual(attachment);
  });

  describe("PhotoCraft (no dirty signal)", () => {
    const PSD = entry({ id: 11, name: "poster.psd", file_type: "images", mime: "image/vnd.adobe.photoshop" });
    /** poster.psd open in PhotoCraft, loaded. */
    async function openPicture() {
      const server = stubFilesServer({ items: [...ITEMS, PSD], editorUrl: EDITOR });
      const ed = await openEditor({ kind: "file", file: PSD });
      expect(useEditorStore.getState().session?.editor.app).toBe("photocraft");
      await ed.send({ rave: "ready", formats: 1 });
      await waitFor(() => expect(ed.sent().some((m) => m.rave === "open")).toBe(true));
      await ed.send({ rave: "loaded" });
      return { ...server, ...ed };
    }
    const saves = (sent: () => Record<string, unknown>[]) => sent().filter((m) => m.rave === "save").length;

    it("saves on Save without asking anything", async () => {
      const { fetchMock, send, sent } = await openPicture();
      fireEvent.click(screen.getByTestId("editor-save"));
      await waitFor(() => expect(saves(sent)).toBe(1));
      await send({ rave: "save", bytes: bytes("layers"), name: "poster.psd" });
      await waitFor(() => expect(putCalls(fetchMock)).toHaveLength(1));
      await waitFor(() => expect(screen.getByTestId("editor-status").textContent).toContain("saved"));
      // Saved again from inside the app (File > Save): stored, no question either.
      await send({ rave: "save", bytes: bytes("more layers"), name: "poster.psd" });
      await waitFor(() => expect(putCalls(fetchMock)).toHaveLength(2));
      expect(screen.queryByRole("alertdialog")).toBeNull();
      expect(useEditorStore.getState().session).not.toBeNull();
    });

    it("asks once on close, however often Close is pressed, and its Save saves and closes", async () => {
      const { fetchMock, send, sent } = await openPicture();
      fireEvent.click(screen.getByTestId("editor-close"));
      fireEvent.click(screen.getByTestId("editor-close"));
      const ask = await screen.findByRole("alertdialog", { name: "Unsaved changes" });
      expect(ask.textContent).toContain("cannot tell whether there are unsaved changes");
      fireEvent.click(within(ask).getByRole("button", { name: "Save" }));
      await waitFor(() => expect(saves(sent)).toBe(1));
      await send({ rave: "save", bytes: bytes("layers"), name: "poster.psd" });
      await waitFor(() => expect(useEditorStore.getState().session).toBeNull());
      expect(putCalls(fetchMock)).toHaveLength(1);
      // Nothing left asking about an editor that has gone.
      await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    });

    it("withdraws its question when the editor goes away meanwhile, and never closes a session opened since", async () => {
      await openPicture();
      fireEvent.click(screen.getByTestId("editor-close"));
      await screen.findByRole("alertdialog", { name: "Unsaved changes" });
      act(() => useEditorStore.getState().close());
      await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
      expect(useEditorStore.getState().session).toBeNull();
    });
  });
});
