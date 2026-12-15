import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { AttachmentPreviewer, isHeic, isJp2, isPsd } from "../AttachmentPreviewer";
import type { Attachment } from "@/types/message";

/* HEIC pictures (iPhone photos, #102): only Safari shows them, so the server's JPEG is shown. */

const file = (id: string, filename: string, content_type: string): Attachment => ({ id, filename, content_type, size: 2_000_000, content_id: null, inline: false });

describe("HEIC pictures in the previewer", () => {
  it("are told by type or name", () => {
    expect(isHeic("image/heic")).toBe(true);
    expect(isHeic("IMAGE/HEIF; name=x")).toBe(true);
    expect(isHeic("application/octet-stream", "IMG_0001.HEIC")).toBe(true);
    expect(isHeic("image/jpeg", "a.jpg")).toBe(false);
  });

  it("show the server's JPEG when it converts them, and no thumbnail of the original", () => {
    const files = [file("0", "IMG_0001.HEIC", "application/octet-stream"), file("1", "b.jpg", "image/jpeg")];
    render(<AttachmentPreviewer attachments={files} baseUrl="/api/f" accountId={null} initialIndex={0} onClose={() => {}} heicPreview />);
    const srcs = Array.from(document.querySelectorAll("img")).map((i) => i.getAttribute("src"));
    expect(srcs).toContain("/api/f/0/preview.jpg");
    expect(srcs).not.toContain("/api/f/0");
  });

  it("are a download without the conversion", () => {
    render(<AttachmentPreviewer attachments={[file("0", "IMG_0001.heic", "image/heic")]} baseUrl="/api/f" accountId={null} initialIndex={0} onClose={() => {}} />);
    expect(Array.from(document.querySelectorAll("img")).map((i) => i.getAttribute("src"))).not.toContain("/api/f/0/preview.jpg");
  });
});

/* Photoshop files: no browser shows them, so the server's JPEG of their composite is shown, in every build. */
describe("PSD files in the previewer", () => {
  it("are told by type or name", () => {
    expect(isPsd("image/vnd.adobe.photoshop")).toBe(true);
    expect(isPsd("application/octet-stream", "poster.PSD")).toBe(true);
    expect(isPsd("application/octet-stream", "huge.psb")).toBe(true);
    expect(isPsd("image/png", "a.png")).toBe(false);
  });

  it("show the server's JPEG without the HEIC capability, whatever their size", () => {
    const big = { ...file("0", "poster.psd", "image/vnd.adobe.photoshop"), size: 300_000_000 };
    render(<AttachmentPreviewer attachments={[big, file("1", "b.jpg", "image/jpeg")]} baseUrl="/api/f" accountId={null} initialIndex={0} onClose={() => {}} />);
    const srcs = Array.from(document.querySelectorAll("img")).map((i) => i.getAttribute("src"));
    expect(srcs).toContain("/api/f/0/preview.jpg");
    expect(srcs).not.toContain("/api/f/0");
  });
});

/* JPEG 2000 files: browsers no longer show them, so the server's JPEG is shown, in every build. */
describe("JPEG 2000 files in the previewer", () => {
  it("are told by type or name", () => {
    expect(isJp2("image/jp2")).toBe(true);
    expect(isJp2("IMAGE/JPX; name=x")).toBe(true);
    expect(isJp2("application/octet-stream", "scan.J2K")).toBe(true);
    expect(isJp2("application/octet-stream", "map.jpf")).toBe(true);
    expect(isJp2("image/jpeg", "a.jpg")).toBe(false);
  });

  it("show the server's JPEG without the HEIC capability, and no thumbnail of the original", () => {
    render(<AttachmentPreviewer attachments={[file("0", "scan.jp2", "image/jp2"), file("1", "b.jpg", "image/jpeg")]} baseUrl="/api/f" accountId={null} initialIndex={0} onClose={() => {}} />);
    const srcs = Array.from(document.querySelectorAll("img")).map((i) => i.getAttribute("src"));
    expect(srcs).toContain("/api/f/0/preview.jpg");
    expect(srcs).not.toContain("/api/f/0");
  });
});
