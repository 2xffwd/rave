import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AttachFromFilesDialog } from "@/components/files/AttachFromFilesDialog";
import { useAuthStore } from "@/stores/useAuthStore";
import { entry, immichAsset, stubFilesServer } from "@/test/filesServer";
import { fileTargetOf } from "../NoteFiles";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

beforeEach(() => {
  useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("Notes → links to attachments and files", () => {
  it("opens attachment: and files: links in the viewer, nothing else", () => {
    expect(fileTargetOf("attachment:att1")).toEqual({ attachment: "att1" });
    expect(fileTargetOf("files:42")).toEqual({ file: 42 });
    expect(fileTargetOf("files:x")).toBeNull();
    expect(fileTargetOf("note:abc123")).toBeNull();
    expect(fileTargetOf("https://example.com")).toBeNull();
  });
});

describe("Notes → Insert from Files", () => {
  it("picks any file, however large, to attach or to link to, without Immich", async () => {
    stubFilesServer({
      items: [
        entry({ id: 1, name: "report.pdf", mime: "application/pdf", file_type: "pdf" }),
        entry({ id: 2, name: "video.mp4", mime: "video/mp4", size: 900 * 1024 * 1024 }),
      ],
      immich: { assets: [immichAsset({ id: "c4e997f9-d8df-49de-996f-28e9e108c41e", filename: "beach.jpg" })] },
    });
    const onAttach = vi.fn();
    const onLinkFiles = vi.fn();
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <AttachFromFilesDialog mode="note" onAttach={onAttach} onAttachImmich={() => {}} onLinkFiles={onLinkFiles} onClose={() => {}} />
      </QueryClientProvider>,
    );
    const dialog = await screen.findByRole("dialog", { name: "Insert from Files" });
    const box = (name: string) => within(dialog).getByText(name).closest("label")!.querySelector("input") as HTMLInputElement;
    await waitFor(() => expect(box("video.mp4").disabled).toBe(false));
    expect(within(dialog).queryByRole("tab", { name: "Immich" })).toBeNull();
    fireEvent.click(box("report.pdf"));
    fireEvent.click(box("video.mp4"));
    fireEvent.click(within(dialog).getByTestId("attach-from-files-confirm"));
    expect(onAttach.mock.calls[0][0].map((f: { id: number }) => f.id)).toEqual([1, 2]);
    fireEvent.click(within(dialog).getByTestId("attach-from-files-link-live"));
    expect(onLinkFiles.mock.calls[0][0].map((f: { id: number }) => f.id)).toEqual([1, 2]);
    expect(within(dialog).getByTestId("attach-from-files-link-live").textContent).toBe("Link to the files");
  });
});
