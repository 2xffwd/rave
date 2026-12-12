import { renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeCacheStorage } from "@/test/fakeCaches";

const fetchAccounts = vi.fn();
const apiPostFormData = vi.fn();
vi.mock("@/lib/api", () => ({
  fetchAccounts: () => fetchAccounts(),
  apiPostFormData: (path: string, form: FormData) => apiPostFormData(path, form),
}));
const toast = vi.hoisted(() => ({ error: vi.fn(), warning: vi.fn(), success: vi.fn() }));
vi.mock("sonner", () => ({ toast }));

import { useShareLaunch } from "../useShareLaunch";
import { useMailtoLaunch } from "../useMailtoLaunch";
import { useComposeStore } from "@/stores/useComposeStore";
import { SHARE_CACHE } from "@/lib/shareTarget";
import { useUiStore } from "@/stores/useUiStore";

const ID = "0f8fad5b-d9cb-469f-a165-70867728950e";
const prefix = `${window.location.origin}/__share/${ID}/`;
let storage: FakeCacheStorage;

async function storeShare(meta: object, files: Blob[] = []) {
  const cache = await storage.open(SHARE_CACHE);
  await cache.put(prefix + "meta", { json: async () => meta });
  files.forEach((b, i) => cache.put(`${prefix}file/${i}`, { blob: async () => b }));
}

const stored = async () => (await storage.open(SHARE_CACHE)).entries.size;

beforeEach(() => {
  storage = new FakeCacheStorage();
  vi.stubGlobal("caches", storage);
  sessionStorage.clear();
  useComposeStore.getState().reset();
  fetchAccounts.mockReset();
  apiPostFormData.mockReset();
  toast.error.mockReset();
  toast.warning.mockReset();
});

afterEach(() => vi.unstubAllGlobals());

describe("opening Rave from the share sheet", () => {
  it("keeps a shared link through the login and opens it once signed in", async () => {
    window.history.replaceState(null, "", "/mail?share=inline&title=Article&text=Read%20this&url=https%3A%2F%2Fexample.com%2Fa");
    fetchAccounts.mockRejectedValueOnce(new Error("401"));
    const first = renderHook(() => useShareLaunch());
    await waitFor(() => expect(fetchAccounts).toHaveBeenCalledTimes(1));
    first.unmount();
    expect(window.location.search).toBe("");
    expect(useComposeStore.getState().isOpen).toBe(false);

    fetchAccounts.mockResolvedValue({ accounts: [{ id: "a1" }] });
    renderHook(() => useShareLaunch());
    await waitFor(() => expect(useComposeStore.getState().isOpen).toBe(true));
    const s = useComposeStore.getState();
    expect(s.subject).toBe("Article");
    expect(s.body).toContain("Read this");
    expect(s.body).toContain("https://example.com/a");
    expect(apiPostFormData).not.toHaveBeenCalled();

    // Used once.
    useComposeStore.getState().reset();
    renderHook(() => useShareLaunch());
    await new Promise((r) => setTimeout(r, 20));
    expect(useComposeStore.getState().isOpen).toBe(false);
  });

  it("attaches shared files to the new message and then deletes them", async () => {
    await storeShare(
      {
        at: Date.now(),
        title: "",
        text: "",
        url: "",
        files: [
          { name: "photo.jpg", type: "image/jpeg", size: 3 },
          { name: "doc.pdf", type: "application/pdf", size: 2 },
        ],
        rejected: [],
      },
      [new Blob(["abc"]), new Blob(["pd"])],
    );
    window.history.replaceState(null, "", `/mail?share=${ID}`);
    fetchAccounts.mockResolvedValue({ accounts: [{ id: "a1" }] });
    apiPostFormData.mockImplementation(async (_path: string, form: FormData) => ({
      attachments: (form.getAll("file") as File[]).map((f, i) => ({
        id: `att${i}`,
        filename: f.name,
        content_type: f.type,
        size: f.size,
      })),
    }));

    renderHook(() => useShareLaunch());
    await waitFor(() => expect(useComposeStore.getState().attachments).toHaveLength(2));
    const s = useComposeStore.getState();
    expect(s.isOpen).toBe(true);
    expect(s.draftId).toBeTruthy();
    // One request a file (a proxy in front takes each).
    expect(apiPostFormData.mock.calls.map(([path]) => path)).toEqual([
      `/drafts/${s.draftId}/attachments`,
      `/drafts/${s.draftId}/attachments`,
    ]);
    expect(
      apiPostFormData.mock.calls.map(([, form]) => (form as FormData).getAll("file").map((f) => (f as File).name)),
    ).toEqual([["photo.jpg"], ["doc.pdf"]]);
    expect(s.attachments.map((a) => [a.filename, a.contentType, a.size])).toEqual([
      ["photo.jpg", "image/jpeg", 3],
      ["doc.pdf", "application/pdf", 2],
    ]);
    await waitFor(async () => expect(await stored()).toBe(0));
    expect(sessionStorage.length).toBe(0);
  });

  it("deletes the files also when the upload fails, and says so", async () => {
    await storeShare({ at: Date.now(), title: "T", files: [{ name: "a.png", type: "image/png", size: 1 }] }, [new Blob(["a"])]);
    window.history.replaceState(null, "", `/mail?share=${ID}`);
    fetchAccounts.mockResolvedValue({ accounts: [{ id: "a1" }] });
    apiPostFormData.mockRejectedValue(new Error("too large"));
    renderHook(() => useShareLaunch());
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith(expect.stringContaining("too large")));
    expect(useComposeStore.getState().subject).toBe("T");
    await waitFor(async () => expect(await stored()).toBe(0));
  });

  it("names the files the worker left out", async () => {
    await storeShare({ at: Date.now(), title: "T", files: [], rejected: [{ name: "big.mov", reason: "size" }] });
    window.history.replaceState(null, "", `/mail?share=${ID}`);
    fetchAccounts.mockResolvedValue({ accounts: [{ id: "a1" }] });
    renderHook(() => useShareLaunch());
    await waitFor(() => expect(toast.warning).toHaveBeenCalledWith(expect.stringContaining("big.mov")));
  });

  it("says so when the share did not arrive", async () => {
    window.history.replaceState(null, "", "/mail?share=failed");
    fetchAccounts.mockResolvedValue({ accounts: [{ id: "a1" }] });
    renderHook(() => useShareLaunch());
    await waitFor(() => expect(toast.error).toHaveBeenCalled());
    expect(useComposeStore.getState().isOpen).toBe(false);
  });
});

describe("a share while the app is open", () => {
  it("comes through the launch queue into this window", async () => {
    let consumer: ((p: { targetURL?: string }) => void) | null = null;
    (window as unknown as { launchQueue: unknown }).launchQueue = { setConsumer: (c: typeof consumer) => (consumer = c) };
    window.history.replaceState(null, "", "/mail");
    fetchAccounts.mockResolvedValue({ accounts: [{ id: "a1" }] });
    renderHook(() => {
      useMailtoLaunch();
      useShareLaunch();
    });
    consumer!({ targetURL: "https://mail.example.com/mail?share=inline&title=Hello&text=x" });
    await waitFor(() => expect(useComposeStore.getState().subject).toBe("Hello"));
    useComposeStore.getState().reset();
    consumer!({ targetURL: "https://mail.example.com/mail?share=inline&title=Hello&text=x" });
    await new Promise((r) => setTimeout(r, 20));
    expect(useComposeStore.getState().isOpen).toBe(false);
    delete (window as unknown as { launchQueue?: unknown }).launchQueue;
  });
});

describe("sharing contact cards (vCard) to Rave", () => {
  const vcard = (name: string, email: string) => `BEGIN:VCARD\r\nVERSION:3.0\r\nFN:${name}\r\nEMAIL;TYPE=work:${email}\r\nTEL;TYPE=cell:+1 555 0100\r\nNOTE:Met at the fair\r\nBDAY:1990-04-02\r\nADR;TYPE=home:;;1 Main St;Springfield;;12345;Exampleland\r\nEND:VCARD\r\n`;

  beforeEach(() => {
    fetchAccounts.mockResolvedValue({ accounts: [{ id: "a1" }] });
    useUiStore.setState({ viewMode: "mail", contactId: null, sharedContacts: null });
  });

  it("one card opens Contacts with it (not a message), and the share is deleted", async () => {
    await storeShare({ at: Date.now(), title: "", text: "", url: "", files: [{ name: "alice.vcf", type: "text/x-vcard", size: 1 }] }, [
      new Blob([vcard("Alice Example", "alice@example.com")], { type: "text/x-vcard" }),
    ]);
    window.history.replaceState(null, "", `/mail?share=${ID}`);
    renderHook(() => useShareLaunch());
    await waitFor(() => expect(useUiStore.getState().sharedContacts).not.toBeNull());
    const ui = useUiStore.getState();
    expect(ui.viewMode).toBe("contacts");
    expect(ui.sharedContacts!.cards).toEqual([
      {
        name: "Alice Example",
        emails: [{ types: ["work"], value: "alice@example.com" }],
        phones: [{ types: ["cell"], value: "+1 555 0100" }],
        company: "",
        notes: "Met at the fair",
        birthday: "1990-04-02",
        addresses: [{ types: ["home"], street: "1 Main St", city: "Springfield", region: "", postal_code: "12345", country: "Exampleland" }],
      },
    ]);
    expect(useComposeStore.getState().isOpen).toBe(false);
    await waitFor(async () => expect(await stored()).toBe(0));
  });

  it("several cards (one file or several, also by the .vcf name alone) go to Contacts together", async () => {
    await storeShare(
      {
        at: Date.now(),
        title: "",
        text: "",
        url: "",
        files: [
          { name: "two.vcf", type: "application/octet-stream", size: 1 },
          { name: "carol.vcf", type: "text/vcard", size: 1 },
        ],
      },
      [new Blob([vcard("Alice Example", "alice@example.com") + vcard("Bob Example", "bob@example.com")]), new Blob([vcard("Carol Example", "carol@example.com")])],
    );
    window.history.replaceState(null, "", `/mail?share=${ID}`);
    renderHook(() => useShareLaunch());
    await waitFor(() => expect(useUiStore.getState().sharedContacts).not.toBeNull());
    expect(useUiStore.getState().sharedContacts!.cards.map((c) => c.name)).toEqual(["Alice Example", "Bob Example", "Carol Example"]);
    expect(useUiStore.getState().sharedContacts!.vcf).toContain("FN:Carol Example");
  });

  it("a vCard without a readable contact says so and opens nothing", async () => {
    await storeShare({ at: Date.now(), title: "", text: "", url: "", files: [{ name: "empty.vcf", type: "text/vcard", size: 1 }] }, [
      new Blob(["BEGIN:VCARD\r\nVERSION:3.0\r\nEND:VCARD\r\n"]),
    ]);
    window.history.replaceState(null, "", `/mail?share=${ID}`);
    renderHook(() => useShareLaunch());
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith("The shared file holds no contact Rave can read."));
    expect(useUiStore.getState().sharedContacts).toBeNull();
    expect(useComposeStore.getState().isOpen).toBe(false);
  });

  it("a vCard with other files is a mail share (attached as before)", async () => {
    await storeShare(
      { at: Date.now(), title: "", text: "", url: "", files: [{ name: "a.vcf", type: "text/vcard", size: 1 }, { name: "doc.pdf", type: "application/pdf", size: 1 }] },
      [new Blob([vcard("Alice Example", "alice@example.com")]), new Blob(["%PDF"])],
    );
    window.history.replaceState(null, "", `/mail?share=${ID}`);
    apiPostFormData.mockResolvedValue({ attachments: [] });
    renderHook(() => useShareLaunch());
    await waitFor(() => expect(useComposeStore.getState().isOpen).toBe(true));
    expect(useUiStore.getState().sharedContacts).toBeNull();
  });
});
