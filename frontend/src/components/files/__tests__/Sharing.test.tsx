import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ItemSharingResponse, LinkEntry, PublicLinkResponse } from "@/types/files";
import { ShareDialog, expiryChoices } from "../ShareDialog";
import { SharedByMeView, SharedWithMeView } from "../SharedViews";
import { PublicSharePage, publicApi, tokenFromPath } from "../PublicSharePage";
import { AttachFromFilesDialog } from "../AttachFromFilesDialog";
import { appendLinks, linksBlock } from "@/lib/shareLinks";
import { createDefaultLinks, linkUrl } from "@/hooks/useFileSharing";

const toasts = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast: toasts }));
vi.mock("@/lib/clipboard", () => ({ copyText: vi.fn(async () => true) }));

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const TOKEN = "A".repeat(43);

function link(p: Partial<LinkEntry> = {}): LinkEntry {
  return {
    id: "L1",
    file_id: 5,
    token: TOKEN,
    created_at: 1765000000,
    expires_at: 1765600000,
    has_password: false,
    max_downloads: null,
    downloads: 3,
    last_access_at: null,
    expired: false,
    ...p,
  };
}

type Handler = (method: string, url: string, body: unknown) => Response | undefined;

function stub(handler: Handler) {
  const calls: { method: string; url: string; body?: unknown }[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input).replace(/^.*?\/api/, "");
      const method = init?.method ?? "GET";
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      calls.push({ method, url, body });
      return handler(method, url, body) ?? json(404, { error: { code: "NOT_FOUND" } });
    }),
  );
  return calls;
}

function wrap(ui: ReactNode) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe("Share dialog", () => {
  const sharing = (p: Partial<ItemSharingResponse> = {}): ItemSharingResponse => ({
    settings: { public_links: true, sharing: true, max_days: 0, default_days: 7 },
    links: [],
    shares: [],
    ...p,
  });

  it("offers expiries within the server's cap", () => {
    expect(expiryChoices({ max_days: 0 })).toEqual([1, 7, 30, 90, 365, null]);
    expect(expiryChoices({ max_days: 30 })).toEqual([1, 7, 30]);
  });

  it("makes a link with an expiry and a password, and lists it to copy or remove", async () => {
    let state = sharing();
    const calls = stub((method, url) => {
      if (url === "/files/5/sharing") return json(200, state);
      if (method === "POST" && url === "/files/5/links") {
        state = sharing({ links: [link({ has_password: true })] });
        return json(201, link({ has_password: true }));
      }
      if (method === "DELETE" && url === "/files/links/L1") {
        state = sharing();
        return json(200, { ok: true });
      }
    });
    wrap(<ShareDialog item={{ id: 5, name: "plan.pdf" }} onClose={() => {}} />);
    await screen.findByTestId("share-new-link");
    fireEvent.change(screen.getByTestId("share-expiry"), { target: { value: "30" } });
    fireEvent.change(screen.getByTestId("share-password"), { target: { value: "short" } });
    expect((screen.getByTestId("share-create-link") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByTestId("share-password"), { target: { value: "secret words" } });
    fireEvent.click(screen.getByTestId("share-create-link"));
    await waitFor(() => expect(calls.some((c) => c.method === "POST")).toBe(true));
    expect(calls.find((c) => c.method === "POST")!.body).toEqual({ expires_days: 30, password: "secret words" });
    const row = await screen.findByTestId("share-link-row");
    expect(row.textContent).toContain(`/s/${TOKEN}`);
    fireEvent.click(screen.getByRole("button", { name: /remove link/i }));
    await waitFor(() => expect(calls.some((c) => c.method === "DELETE")).toBe(true));
  });

  it("a password under 4 characters cannot be sent", async () => {
    stub((_m, url) => (url === "/files/5/sharing" ? json(200, sharing()) : undefined));
    wrap(<ShareDialog item={{ id: 5, name: "a" }} onClose={() => {}} />);
    await screen.findByTestId("share-new-link");
    fireEvent.change(screen.getByTestId("share-password"), { target: { value: "abc" } });
    expect((screen.getByTestId("share-create-link") as HTMLButtonElement).disabled).toBe(true);
  });

  it("shares with a user and says why when there is no such user", async () => {
    const calls = stub((method, url, body) => {
      if (url === "/files/5/sharing") return json(200, sharing());
      if (method === "POST" && url === "/files/5/shares") {
        if ((body as { login: string }).login === "nobody@example.com") return json(404, { error: { code: "FILES_SHARE_USER_NOT_FOUND" } });
        return json(201, { id: "S1", file_id: 5, login: "bob@example.com", created_at: 1, last_access_at: null });
      }
    });
    wrap(<ShareDialog item={{ id: 5, name: "a" }} onClose={() => {}} />);
    const input = await screen.findByTestId("share-login");
    fireEvent.change(input, { target: { value: "nobody@example.com" } });
    fireEvent.click(screen.getByTestId("share-add-user"));
    await waitFor(() => expect(toasts.error).toHaveBeenCalledWith(expect.stringMatching(/cannot share with that address/i)));
    fireEvent.change(input, { target: { value: "bob@example.com" } });
    fireEvent.click(screen.getByTestId("share-add-user"));
    await waitFor(() => expect(toasts.success).toHaveBeenCalled());
    expect(calls.filter((c) => c.url === "/files/5/shares").map((c) => c.body)).toEqual([{ login: "nobody@example.com" }, { login: "bob@example.com" }]);
  });

  it("hides what the server has off", async () => {
    stub((_m, url) => (url === "/files/5/sharing" ? json(200, sharing({ settings: { public_links: false, sharing: true, max_days: 0, default_days: 7 } })) : undefined));
    wrap(<ShareDialog item={{ id: 5, name: "a" }} onClose={() => {}} />);
    await screen.findByTestId("share-login");
    expect(screen.queryByTestId("share-new-link")).toBeNull();
    expect(screen.getByTestId("share-links-off").textContent).toMatch(/administrator can turn them on/i);
  });
});

describe("Shared places", () => {
  it("Shared with me lists items with their owner and opens a folder", async () => {
    stub((_m, url) => {
      if (url === "/files/shared-with-me")
        return json(200, { items: [{ id: "S1", owner: "alice@example.com", created_at: 1, item: { id: 3, name: "Project", kind: "folder", file_type: "folder", size: 0, mime: "", modified_at: 1 } }] });
      if (url === "/files/shared-with-me/S1")
        return json(200, {
          owner: "alice@example.com",
          item: { id: 3, name: "Project", kind: "folder", file_type: "folder", size: 0, mime: "", modified_at: 1 },
          path: [{ id: 3, name: "Project" }],
          items: [{ id: 4, name: "plan.txt", kind: "file", file_type: "other", size: 8, mime: "text/plain", modified_at: 1 }],
          total: 1,
        });
    });
    wrap(<SharedWithMeView />);
    const row = await screen.findByText("Project");
    expect(screen.getByText(/alice@example.com/)).toBeTruthy();
    fireEvent.click(row);
    expect(await screen.findByText("plan.txt")).toBeTruthy();
  });

  it("Shared by me shows links and shares with what they did", async () => {
    stub((_m, url) =>
      url === "/files/sharing"
        ? json(200, {
            settings: { public_links: true, sharing: true, max_days: 0, default_days: 7 },
            links: [link({ item: { id: 5, name: "plan.pdf", kind: "file", file_type: "pdf", size: 1, mime: "application/pdf", modified_at: 1 }, max_downloads: 10 })],
            shares: [{ id: "S1", file_id: 9, login: "bob@example.com", created_at: 1, last_access_at: null }],
          })
        : undefined,
    );
    wrap(<SharedByMeView />);
    expect(await screen.findByText("plan.pdf")).toBeTruthy();
    expect(screen.getByText(/3 of 10 downloads/)).toBeTruthy();
    // An item no longer there is said so.
    expect(screen.getByText(/no longer there/i)).toBeTruthy();
    expect(screen.getByText(/with bob@example.com/i)).toBeTruthy();
  });
});

describe("Public link page", () => {
  it("reads the token from the address and builds its API paths", () => {
    expect(tokenFromPath(`/s/${TOKEN}`)).toBe(TOKEN);
    expect(tokenFromPath(`/rave/s/${TOKEN}/`)).toBe(TOKEN);
    expect(tokenFromPath("/s/short")).toBeNull();
    expect(tokenFromPath(`/s/${TOKEN}/../x`)).toBeNull();
    expect(publicApi(TOKEN, "content", { file: 4, folder: null })).toBe(`/api/public/files/${TOKEN}/content?file=4`);
  });

  function at(path: string) {
    window.history.replaceState(null, "", path);
  }

  it("asks for the password first, then shows the file", async () => {
    at(`/s/${TOKEN}`);
    let unlocked = false;
    const calls = stub((method, url) => {
      if (method === "POST" && url === `/public/files/${TOKEN}/unlock`) {
        unlocked = true;
        return new Response(null, { status: 204 });
      }
      if (url === `/public/files/${TOKEN}`) {
        const body: PublicLinkResponse = unlocked
          ? { password_required: false, item: { id: 5, name: "photo.png", kind: "file", file_type: "images", size: 2048, mime: "image/png", modified_at: 1 }, owner: "alice@example.com", limited: false, total: 0 }
          : { password_required: true };
        return json(200, body);
      }
    });
    wrap(<PublicSharePage />);
    const form = await screen.findByTestId("public-password");
    expect(screen.queryByText("photo.png")).toBeNull();
    fireEvent.change(form.querySelector("input")!, { target: { value: "secret" } });
    fireEvent.submit(form);
    expect(await screen.findByText("photo.png")).toBeTruthy();
    expect(calls.find((c) => c.method === "POST")!.body).toEqual({ password: "secret" });
    const img = screen.getByRole("img", { name: "photo.png" });
    expect(img.getAttribute("src")).toBe(`/api/public/files/${TOKEN}/preview`);
    expect(screen.getByTestId("public-download").getAttribute("href")).toBe(`/api/public/files/${TOKEN}/content`);
  });

  it("never previews other types, and lists a folder", async () => {
    at(`/s/${TOKEN}`);
    stub((_m, url) =>
      url === `/public/files/${TOKEN}`
        ? json(200, {
            password_required: false,
            item: { id: 2, name: "Docs", kind: "folder", file_type: "folder", size: 0, mime: "", modified_at: 1 },
            limited: false,
            path: [{ id: 2, name: "Docs" }],
            items: [{ id: 7, name: "x.svg", kind: "file", file_type: "images", size: 10, mime: "image/svg+xml", modified_at: 1 }],
            total: 1,
          })
        : undefined,
    );
    wrap(<PublicSharePage />);
    const item = await screen.findByText("x.svg");
    expect(item.closest("a")!.getAttribute("href")).toBe(`/api/public/files/${TOKEN}/content?file=7`);
    expect(screen.queryByRole("img")).toBeNull();
  });

  it("says when a link is not available", async () => {
    at(`/s/${TOKEN}`);
    stub(() => json(404, { error: { code: "LINK_NOT_FOUND" } }));
    wrap(<PublicSharePage />);
    expect((await screen.findByTestId("public-not-available")).textContent).toMatch(/expired or was removed/i);
  });
});

describe("Insert links in a message", () => {
  it("escapes names and links in HTML and appends plain lines", () => {
    const links = [{ name: "<b>a</b>.pdf", size: "2 MB", url: `https://mail.example.com/s/${TOKEN}` }];
    const html = linksBlock(links, true, "Until soon");
    expect(html).toBe(`<p><a href="https://mail.example.com/s/${TOKEN}">&lt;b&gt;a&lt;/b&gt;.pdf</a> (2 MB)</p><p>Until soon</p>`);
    expect(appendLinks("<p>Hi</p>", html, true)).toBe(`<p>Hi</p>${html}`);
    const text = linksBlock(links, false);
    expect(appendLinks("Hi\n\n", text, false)).toBe(`Hi\n\n<b>a</b>.pdf (2 MB): https://mail.example.com/s/${TOKEN}\n`);
    expect(linkUrl(TOKEN, "https://mail.example.com")).toBe(`https://mail.example.com/s/${TOKEN}`);
  });

  it("asks for the server's default expiry, within its cap", async () => {
    const calls = stub((method, url) => {
      if (method === "GET" && url === "/files/8/sharing")
        return json(200, { settings: { public_links: true, sharing: true, max_days: 3, default_days: 3 }, links: [], shares: [] });
      if (method === "POST" && url.endsWith("/links")) return json(201, link());
      return undefined;
    });
    const made = await createDefaultLinks([8, 9]);
    expect(made).toHaveLength(2);
    const posts = calls.filter((c) => c.method === "POST");
    expect(posts.map((c) => c.url)).toEqual(["/files/8/links", "/files/9/links"]);
    expect(posts.every((c) => (c.body as { expires_days: number }).expires_days === 3)).toBe(true);
  });

  it("lets files over the attachment limit go as links, not as attachments", async () => {
    const big = { id: 8, parent_id: null, name: "video.mp4", kind: "file", file_type: "other", size: 500 * 1024 * 1024, mime: "video/mp4", created_at: 1, modified_at: 1, trashed_at: null, etag: "e", version_id: 1, source: "upload", source_message: null, source_chat: null, tags: [] };
    stub((_m, url) => (url.startsWith("/files?") || url === "/files" ? json(200, { items: [big], total: 1, path: [] }) : undefined));
    const onLinks = vi.fn();
    wrap(<AttachFromFilesDialog onAttach={() => {}} onInsertLinks={onLinks} onClose={() => {}} />);
    const box = await screen.findByRole("checkbox");
    expect((box as HTMLInputElement).disabled).toBe(false);
    fireEvent.click(box);
    expect((screen.getByTestId("attach-from-files-confirm") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByTestId("attach-from-files-links"));
    expect(onLinks).toHaveBeenCalledWith([expect.objectContaining({ id: 8 })]);
  });
});
