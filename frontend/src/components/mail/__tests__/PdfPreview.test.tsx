import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// pdf.js is mocked: a document of `pages` pages, each 600x800 pt, whose
// render() resolves at once.
const pdfjs = vi.hoisted(() => {
  class PasswordException extends Error {
    name = "PasswordException";
  }
  const state = {
    pages: 3,
    fail: null as Error | null,
    renders: [] as { page: number; width: number; height: number }[],
    getDocumentArgs: [] as unknown[],
    destroyed: 0,
  };
  const getDocument = (args: unknown) => {
    state.getDocumentArgs.push(args);
    const doc = {
      numPages: state.pages,
      getPage: async (n: number) => ({
        getViewport: ({ scale }: { scale: number }) => ({ width: 600 * scale, height: 800 * scale }),
        render: ({ canvas }: { canvas: HTMLCanvasElement }) => {
          state.renders.push({ page: n, width: canvas.width, height: canvas.height });
          return { promise: Promise.resolve(), cancel: () => {} };
        },
        cleanup: () => true,
      }),
    };
    return {
      promise: state.fail ? Promise.reject(state.fail) : Promise.resolve(doc),
      destroy: async () => {
        state.destroyed++;
      },
    };
  };
  return { state, PasswordException, getDocument };
});

vi.mock("pdfjs-dist", () => ({
  GlobalWorkerOptions: { workerSrc: "" },
  version: "9.9.9",
  getDocument: pdfjs.getDocument,
}));

import PdfPreview, { MAX_RENDERED } from "../ReadingPane/PdfPreview";
import { AttachmentPreviewer } from "../ReadingPane/AttachmentPreviewer";
import { GlobalWorkerOptions } from "pdfjs-dist";

// IntersectionObserver stand-in: tests decide which pages are near.
let observer: { cb: IntersectionObserverCallback; els: Element[] } | null = null;
class FakeIO {
  constructor(cb: IntersectionObserverCallback) {
    observer = { cb, els: [] };
  }
  observe(el: Element) {
    observer!.els.push(el);
  }
  disconnect() {}
  unobserve() {}
}

function setNear(pages: number[]) {
  const entries = observer!.els.map((el) => ({
    target: el,
    isIntersecting: pages.includes(Number((el as HTMLElement).dataset.page)),
  })) as unknown as IntersectionObserverEntry[];
  act(() => observer!.cb(entries, {} as IntersectionObserver));
}

const fetchMock = vi.fn();

beforeEach(() => {
  pdfjs.state.pages = 3;
  pdfjs.state.fail = null;
  pdfjs.state.renders = [];
  pdfjs.state.getDocumentArgs = [];
  pdfjs.state.destroyed = 0;
  observer = null;
  vi.stubGlobal("IntersectionObserver", FakeIO);
  fetchMock.mockReset();
  fetchMock.mockResolvedValue(new Response(new Uint8Array([37, 80, 68, 70]), { status: 200 }));
  vi.stubGlobal("fetch", fetchMock);
  // A 824 px wide dialog: pages fit at 800 px.
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(824);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(600);
  Object.defineProperty(window, "devicePixelRatio", { value: 2, configurable: true });
});

afterEach(async () => {
  // The previewer's dialog (Radix FocusScope) moves focus back in a zero timeout after it unmounts;
  // let that run now, not after the file's jsdom is gone (an unhandled error in CI otherwise).
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const fallback = <p>no preview</p>;

describe("PdfPreview", () => {
  it("fetches the PDF with credentials and renders the near pages at device pixel ratio", async () => {
    render(<PdfPreview url="/api/messages/f/1/attachments/0?account_id=a" fallback={fallback} />);
    await screen.findByTestId("pdf-preview");

    expect(fetchMock).toHaveBeenCalledWith("/api/messages/f/1/attachments/0?account_id=a", expect.objectContaining({ credentials: "same-origin" }));
    expect(GlobalWorkerOptions.workerSrc).toBe("/pdfjs/9.9.9/pdf.worker.min.js");
    expect(pdfjs.state.getDocumentArgs[0]).toMatchObject({
      wasmUrl: "/pdfjs/9.9.9/wasm/",
      standardFontDataUrl: "/pdfjs/9.9.9/standard_fonts/",
      // Huge images are left out instead of filling memory.
      maxImageSize: 67_108_864,
    });

    const pages = document.querySelectorAll<HTMLElement>("[data-page]");
    expect(pages).toHaveLength(3);
    expect(pages[0].style.width).toBe("800px");
    expect(pages[0].style.height).toBe("1067px");
    expect(screen.getByTestId("pdf-page-counter").textContent).toBe("Page 1 of 3");

    setNear([1, 2]);
    await waitFor(() => expect(pdfjs.state.renders.map((r) => r.page).sort()).toEqual([1, 2]));
    // 800 css px at devicePixelRatio 2.
    expect(pdfjs.state.renders[0]).toMatchObject({ width: 1600, height: 2133 });
    await waitFor(() => expect(pages[0].querySelector("canvas")).not.toBeNull());
    expect(pages[2].querySelector("canvas")).toBeNull();
  });

  it("gives a page's canvas back when it leaves the viewport", async () => {
    render(<PdfPreview url="/a.pdf" fallback={fallback} />);
    await screen.findByTestId("pdf-preview");
    setNear([1]);
    const first = document.querySelector<HTMLElement>('[data-page="1"]')!;
    await waitFor(() => expect(first.querySelector("canvas")).not.toBeNull());
    setNear([2]);
    await waitFor(() => expect(first.querySelector("canvas")).toBeNull());
  });

  it("keeps at most MAX_RENDERED pages rendered", async () => {
    pdfjs.state.pages = 40;
    render(<PdfPreview url="/big.pdf" fallback={fallback} />);
    await screen.findByTestId("pdf-preview");
    setNear(Array.from({ length: 30 }, (_, i) => i + 1));
    await waitFor(() => expect(document.querySelectorAll("canvas")).toHaveLength(MAX_RENDERED));
    const drawn = [...new Set(pdfjs.state.renders.map((r) => r.page))].sort((a, b) => a - b);
    expect(drawn).toEqual(Array.from({ length: MAX_RENDERED }, (_, i) => i + 1));
  });

  it("zooms with the buttons", async () => {
    render(<PdfPreview url="/a.pdf" fallback={fallback} />);
    await screen.findByTestId("pdf-preview");
    const first = document.querySelector<HTMLElement>('[data-page="1"]')!;
    fireEvent.click(screen.getByRole("button", { name: "Zoom in" }));
    expect(first.style.width).toBe("1000px");
    fireEvent.click(screen.getByRole("button", { name: "Fit to width" }));
    expect(first.style.width).toBe("800px");
    fireEvent.click(screen.getByRole("button", { name: "Zoom out" }));
    expect(first.style.width).toBe("640px");
  });

  it("shows the fallback for a password-protected PDF", async () => {
    pdfjs.state.fail = new pdfjs.PasswordException("No password given");
    render(<PdfPreview url="/locked.pdf" fallback={fallback} />);
    expect(await screen.findByText("no preview")).toBeTruthy();
  });

  it("shows the fallback when the download fails", async () => {
    fetchMock.mockResolvedValue(new Response("gone", { status: 404 }));
    render(<PdfPreview url="/missing.pdf" fallback={fallback} />);
    expect(await screen.findByText("no preview")).toBeTruthy();
    expect(pdfjs.state.getDocumentArgs).toHaveLength(0);
  });

  it("asks a busy server again after the wait it names", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      fetchMock
        .mockResolvedValueOnce(new Response("{}", { status: 429, headers: { "retry-after": "5" } }))
        .mockResolvedValueOnce(new Response("{}", { status: 503, headers: { "retry-after": "10" } }));
      render(<PdfPreview url="/busy.pdf" fallback={fallback} />);
      await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(1));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5000);
      });
      await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(2));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(10000);
      });
      await screen.findByTestId("pdf-preview");
      expect(fetchMock).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("gives up on a busy server without Retry-After", async () => {
    fetchMock.mockResolvedValue(new Response("{}", { status: 503 }));
    render(<PdfPreview url="/busy.pdf" fallback={fallback} />);
    expect(await screen.findByText("no preview")).toBeTruthy();
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("stops the download when closed", async () => {
    fetchMock.mockReturnValueOnce(new Promise<Response>(() => {}));
    const { unmount } = render(<PdfPreview url="/slow.pdf" fallback={fallback} />);
    await waitFor(() => expect(fetchMock).toHaveBeenCalled());
    const signal = (fetchMock.mock.calls[0][1] as RequestInit).signal!;
    expect(signal.aborted).toBe(false);
    unmount();
    expect(signal.aborted).toBe(true);
  });

  it("offers documents of too many pages as a download", async () => {
    pdfjs.state.pages = 501;
    render(<PdfPreview url="/long.pdf" fallback={fallback} tooLong={(n) => <p>{n} pages</p>} />);
    expect(await screen.findByText("501 pages")).toBeTruthy();
    expect(document.querySelectorAll("[data-page]")).toHaveLength(0);
    expect(pdfjs.state.destroyed).toBe(1);
  });

  it("destroys the document when closed", async () => {
    const { unmount } = render(<PdfPreview url="/a.pdf" fallback={fallback} />);
    await screen.findByTestId("pdf-preview");
    unmount();
    expect(pdfjs.state.destroyed).toBe(1);
  });
});

describe("AttachmentPreviewer with a PDF", () => {
  const pdf = { id: "0", filename: "report.pdf", content_type: "application/pdf", size: 1234, content_id: null, inline: false };

  it("draws it with pdf.js instead of a frame", async () => {
    render(<AttachmentPreviewer attachments={[pdf]} baseUrl="/api/x" accountId="acc" initialIndex={0} onClose={() => {}} />);
    await screen.findByTestId("pdf-preview");
    expect(document.querySelector("iframe")).toBeNull();
    expect(fetchMock).toHaveBeenCalledWith("/api/x/0?account_id=acc", expect.objectContaining({ credentials: "same-origin" }));
  });

  it("says why a very long PDF is only a download", async () => {
    pdfjs.state.pages = 900;
    render(<AttachmentPreviewer attachments={[pdf]} baseUrl="/api/x" accountId={null} initialIndex={0} onClose={() => {}} />);
    expect(await screen.findByText(/This document has 900 pages, too many to show here/)).toBeTruthy();
  });

  it("offers the download when the PDF cannot be read", async () => {
    pdfjs.state.fail = new pdfjs.PasswordException("No password given");
    render(<AttachmentPreviewer attachments={[pdf]} baseUrl="/api/x" accountId={null} initialIndex={0} onClose={() => {}} />);
    expect(await screen.findByText(/This PDF cannot be shown here/)).toBeTruthy();
    const link = screen.getAllByRole("link", { name: /Download/ }).find((a) => a.textContent?.includes("Download"))!;
    expect(link.getAttribute("href")).toBe("/api/x/0");
    expect(document.querySelector("iframe")).toBeNull();
  });
});

describe("AttachmentPreviewer with an office document", () => {
  const docx = {
    id: "2",
    filename: "plan.docx",
    content_type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    size: 2048,
    content_id: null,
    inline: false,
  };

  it("shows the server's PDF conversion with pdf.js when the server has office_preview", async () => {
    let finish: (r: Response) => void = () => {};
    fetchMock.mockReturnValueOnce(new Promise<Response>((resolve) => (finish = resolve)));
    render(<AttachmentPreviewer attachments={[docx]} baseUrl="/api/x" accountId="acc" initialIndex={0} onClose={() => {}} officePreview />);
    // The first conversion takes a few seconds.
    expect(await screen.findByText("Converting the document for preview…")).toBeTruthy();
    expect(fetchMock).toHaveBeenCalledWith("/api/x/2/preview.pdf?account_id=acc", expect.objectContaining({ credentials: "same-origin" }));
    finish(new Response(new Uint8Array([37, 80, 68, 70]), { status: 200 }));
    await screen.findByTestId("pdf-preview");
  });

  it("offers the download when the conversion fails", async () => {
    fetchMock.mockResolvedValueOnce(new Response("{}", { status: 422 }));
    render(<AttachmentPreviewer attachments={[docx]} baseUrl="/api/x" accountId={null} initialIndex={0} onClose={() => {}} officePreview />);
    expect(await screen.findByText(/This document cannot be previewed here/)).toBeTruthy();
    const link = screen.getAllByRole("link", { name: /Download/ }).find((a) => a.textContent?.includes("Download"))!;
    expect(link.getAttribute("href")).toBe("/api/x/2");
  });

  it("stays a download without the capability", async () => {
    render(<AttachmentPreviewer attachments={[docx]} baseUrl="/api/x" accountId={null} initialIndex={0} onClose={() => {}} />);
    expect(screen.getByText("Preview not available for this file type")).toBeTruthy();
    expect(fetchMock).not.toHaveBeenCalled();
    expect(screen.queryByTestId("pdf-preview")).toBeNull();
  });

  it("keeps CSV as text and refuses office types under a foreign name", async () => {
    const csv = { ...docx, id: "3", filename: "data.csv", content_type: "text/csv" };
    const exe = { ...docx, id: "4", filename: "setup.exe" };
    const { unmount } = render(<AttachmentPreviewer attachments={[csv]} baseUrl="/api/x" accountId={null} initialIndex={0} onClose={() => {}} officePreview />);
    await waitFor(() => expect(fetchMock).toHaveBeenCalledWith("/api/x/3", expect.anything()));
    unmount();
    fetchMock.mockClear();
    render(<AttachmentPreviewer attachments={[exe]} baseUrl="/api/x" accountId={null} initialIndex={0} onClose={() => {}} officePreview />);
    expect(screen.getByText("Preview not available for this file type")).toBeTruthy();
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
