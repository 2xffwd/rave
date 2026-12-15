import { render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useFileList } from "@/hooks/useFiles";
import { useAuthStore } from "@/stores/useAuthStore";
import { entry, stubFilesServer } from "@/test/filesServer";
import { FilePreview } from "../FilePreview";

function Preview({ initial }: { initial: number }) {
  const list = useFileList(null);
  if (!list.data) return null;
  return <FilePreview files={list.data.items} initial={initial} onClose={() => {}} />;
}

beforeEach(() => {
  useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
});
afterEach(() => vi.unstubAllGlobals());

describe("Picture previews made by the server (PSD, HEIC)", () => {
  it("ask for the version after the account with &, not a second ?", async () => {
    stubFilesServer({
      items: [entry({ id: 3, name: "poster.psd", mime: "image/vnd.adobe.photoshop", file_type: "images", etag: "e3" })],
      capabilities: ["files", "psd_preview"],
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <Preview initial={3} />
      </QueryClientProvider>,
    );
    await waitFor(() => {
      const src = Array.from(document.querySelectorAll("img"))
        .map((i) => i.getAttribute("src") ?? "")
        .find((s) => s.includes("/files/3/preview.jpg"));
      expect(src).toBeDefined();
      expect(src).toMatch(/\/files\/3\/preview\.jpg\?account_id=a1&v=e3$/);
      expect(src!.split("?")).toHaveLength(2);
    });
    expect(screen.queryByText(/error/i)).toBeNull();
  });
});
