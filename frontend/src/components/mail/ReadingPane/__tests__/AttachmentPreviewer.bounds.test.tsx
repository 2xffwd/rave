import { render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AttachmentPreviewer, TEXT_PREVIEW_BYTES, readTextStart } from "../AttachmentPreviewer";
import type { Attachment } from "@/types/message";

/*
 * The previewer also shows My files (up to 2 GB each, hundreds per folder):
 * what it loads is bounded, not the whole folder or the whole file.
 */

const file = (id: string, filename: string, content_type: string, size: number): Attachment => ({
  id,
  filename,
  content_type,
  size,
  content_id: null,
  inline: false,
});

afterEach(() => vi.unstubAllGlobals());

describe("the attachment previewer's bounds", () => {
  it("loads thumbnails only near the picture shown, lazily, and not of huge pictures", () => {
    const photos = Array.from({ length: 300 }, (_, i) => file(String(i), `p${i}.jpg`, "image/jpeg", i === 3 ? 40 * 1024 * 1024 : 2_000_000));
    render(<AttachmentPreviewer attachments={photos} baseUrl="/api/f" accountId={null} initialIndex={0} onClose={() => {}} />);
    const strip = screen.getAllByRole("button").filter((b) => b.title.startsWith("p"));
    expect(strip).toHaveLength(300);
    const thumbs = strip.flatMap((b) => Array.from(b.querySelectorAll("img")));
    // 0..10 near the first, less the 40 MB one.
    expect(thumbs.map((i) => i.getAttribute("src"))).toEqual(["/api/f/0", "/api/f/1", "/api/f/2", "/api/f/4", "/api/f/5", "/api/f/6", "/api/f/7", "/api/f/8", "/api/f/9", "/api/f/10"]);
    expect(thumbs.every((i) => i.getAttribute("loading") === "lazy")).toBe(true);
  });

  it("offers a huge picture as a download instead of decoding it", () => {
    render(<AttachmentPreviewer attachments={[file("1", "scan.tif", "image/tiff", 900 * 1024 * 1024)]} baseUrl="/api/f" accountId={null} initialIndex={0} onClose={() => {}} />);
    expect(screen.getByText("This file is too large to preview here. Download it to open it.")).toBeTruthy();
    expect(document.querySelector("img")).toBeNull();
  });

  it("reads only the start of a large text file and says so", async () => {
    const chunk = new TextEncoder().encode("x".repeat(64 * 1024));
    let pulled = 0;
    const body = new ReadableStream<Uint8Array>({
      pull(c) {
        pulled += chunk.length;
        c.enqueue(chunk);
      },
    });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(body)));
    render(<AttachmentPreviewer attachments={[file("1", "huge.log", "text/plain", 1_500_000_000)]} baseUrl="/api/f" accountId={null} initialIndex={0} onClose={() => {}} />);
    expect(await screen.findByTestId("text-preview-cut")).toBeTruthy();
    expect(screen.getByText(/^Showing the first 1(\.0)? MB\. Download for the full file\.$/)).toBeTruthy();
    expect(document.querySelector("pre")!.textContent!.length).toBe(TEXT_PREVIEW_BYTES);
    expect(pulled).toBeLessThan(TEXT_PREVIEW_BYTES * 2);
  });

  it("reads a small text whole", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response("héllo\nwörld")));
    await expect(readTextStart("/x", 1024)).resolves.toEqual({ text: "héllo\nwörld", cut: false });
    render(<AttachmentPreviewer attachments={[file("1", "a.txt", "text/plain", 13)]} baseUrl="/api/f" accountId={null} initialIndex={0} onClose={() => {}} />);
    await waitFor(() => expect(document.querySelector("pre")?.textContent).toBe("héllo\nwörld"));
    expect(screen.queryByTestId("text-preview-cut")).toBeNull();
  });
});
