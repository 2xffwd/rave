import { fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";

const { exportMbox, demo } = vi.hoisted(() => ({ exportMbox: vi.fn(async () => {}), demo: { on: false } }));
vi.mock("@/hooks/useExportMbox", () => ({ useExportMbox: () => exportMbox }));
vi.mock("@/hooks/useFolders", () => ({
  useDeleteFolder: () => ({ mutate: vi.fn(), isPending: false }),
  useMarkAllRead: () => ({ mutate: vi.fn(), isPending: false }),
}));
vi.mock("@/hooks/usePgp", () => ({ useServerCapability: () => demo.on }));

import { FolderContextMenu } from "../FolderContextMenu";

function renderMenu() {
  const queryClient = new QueryClient();
  queryClient.setQueryData(["folders"], { folders: [{ name: "Projects", id: "projects-id" }] });
  render(
    <QueryClientProvider client={queryClient}>
      <FolderContextMenu folderName="Projects" onRename={vi.fn()}>
        <span>Projects</span>
      </FolderContextMenu>
    </QueryClientProvider>,
  );
  fireEvent.contextMenu(screen.getByText("Projects"));
}

beforeEach(() => {
  exportMbox.mockClear();
  demo.on = false;
});

describe("folder menu: export as mbox", () => {
  it("exports the whole folder by its id", () => {
    renderMenu();
    fireEvent.click(screen.getByRole("button", { name: "Export folder (mbox)" }));
    expect(exportMbox).toHaveBeenCalledWith({ kind: "folder", folder: "projects-id" });
  });

  it("is locked in the demo, with why", () => {
    demo.on = true;
    renderMenu();
    const item = screen.getByRole("button", { name: /Export folder \(mbox\)/ });
    expect(item.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(item);
    expect(exportMbox).not.toHaveBeenCalled();
    expect(item.textContent).toMatch(/jobs over many messages are turned off/);
  });
});
