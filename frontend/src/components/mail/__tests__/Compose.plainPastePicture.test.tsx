import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";

const h = vi.hoisted(() => ({
  upload: vi.fn(),
  toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn(), info: vi.fn(), dismiss: vi.fn() }),
}));

vi.mock("sonner", () => ({ toast: h.toast }));
vi.mock("@/hooks/useCompose", () => {
  const m = () => ({ isPending: false, mutate: vi.fn(), mutateAsync: vi.fn() });
  return {
    useEnqueueOutbox: m,
    useCancelOutbox: m,
    useSaveDraft: m,
    useUploadAttachment: () => ({ isPending: false, mutate: h.upload, mutateAsync: vi.fn() }),
    useDeleteAttachment: m,
    useDeleteDraft: m,
    fetchPgpBody: vi.fn(),
  };
});
vi.mock("@/hooks/usePgp", () => ({ usePgpKeys: () => ({ data: [] }), useServerCapability: () => false }));
vi.mock("@/hooks/useIdentities", () => ({ useIdentities: () => ({ data: [] }) }));
vi.mock("@/hooks/useDisplayPreferences", () => ({ useDisplayPreferences: () => ({ data: { undo_send_delay: 5 } }) }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("@/hooks/useAutocomplete", () => ({ useAutocomplete: () => ({ results: [] }) }));
vi.mock("@tanstack/react-query", () => ({ useQueryClient: () => ({ setQueryData: vi.fn() }), useQuery: () => ({ data: undefined }) }));
vi.mock("next/dynamic", () => ({ default: () => () => <div data-testid="rich-text-editor" /> }));

import { ComposeDialog } from "../ComposeDialog";
import { useComposeStore } from "@/stores/useComposeStore";

describe("a picture pasted into a plain-text mail", () => {
  it("turns the mail into rich text with the picture where the cursor was", async () => {
    h.upload.mockImplementation((_v: unknown, opts: { onSuccess: (d: unknown) => void }) =>
      opts.onSuccess({ attachments: [{ id: "a1", filename: "shot.png", content_type: "image/png", size: 10 }] }),
    );
    act(() => useComposeStore.getState().openCompose());
    renderWithIntl(<ComposeDialog />);
    act(() => useComposeStore.setState({ body: "Hi <you>\nsee below", isHtml: false }));
    const area = document.querySelector("[data-compose-body] textarea") as HTMLTextAreaElement;
    area.setSelectionRange(9, 9);
    const file = new File(["png"], "shot.png", { type: "image/png" });
    fireEvent.paste(area, { clipboardData: { files: [], items: [{ kind: "file", getAsFile: () => file }] } });
    await waitFor(() => expect(useComposeStore.getState().isHtml).toBe(true));
    const body = useComposeStore.getState().body;
    expect(body.startsWith("<p>Hi &lt;you&gt;</p>")).toBe(true);
    expect(body).toMatch(/<img src="[^"]*\/attachments\/a1\/content[^"]*"/);
    expect(body.endsWith("<p>see below</p>")).toBe(true);
    expect(h.toast.info).toHaveBeenCalled();
    expect(screen.getByTestId("rich-text-editor")).toBeTruthy();
  });
});
