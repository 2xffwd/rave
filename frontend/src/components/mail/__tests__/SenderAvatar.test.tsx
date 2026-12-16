import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { MessageHeader } from "@/types/message";
import { MessageListItem } from "../MessageListItem";
import type { RowSwipe } from "@/lib/swipe";

const { senderImage } = vi.hoisted(() => ({ senderImage: { value: undefined as string | undefined } }));
vi.mock("@/hooks/useSenderImage", () => ({ useSenderImage: () => senderImage.value }));
vi.mock("@/hooks/useMessages", () => ({
  useUpdateFlags: () => ({ mutate: vi.fn() }),
  usePrefetchMessage: () => vi.fn(),
}));

const message = {
  uid: 7,
  folder_id: "f",
  folder_name: "INBOX",
  subject: "Hello",
  from_address: "news@shop.example",
  from_name: "Shop",
  to_addresses: "",
  date: "2026-12-01T10:00:00Z",
  flags: "",
  size: 1,
  has_attachments: false,
  snippet: "",
  reaction: null,
  tags: [],
  thread_count: 1,
  unread_count: 0,
} as unknown as MessageHeader;

function row(props: Partial<React.ComponentProps<typeof MessageListItem>> = {}) {
  return render(
    <MessageListItem
      message={message}
      isSelected={false}
      density="comfortable"
      onClick={vi.fn()}
      bulkSelectMode={false}
      isBulkSelected={false}
      onBulkToggle={vi.fn()}
      effectiveAnimationMode="medium"
      {...props}
    />,
  );
}

describe("sender circles in the message list", () => {
  it("phones show the circle by default", () => {
    row({ mobile: true });
    expect(screen.getByTestId("avatar-flipper")).toBeTruthy();
    expect(screen.getByText("S")).toBeTruthy();
  });

  it("phones without circles keep a small selection box", () => {
    const toggle = vi.fn();
    row({ mobile: true, showAvatar: false, onBulkToggle: toggle });
    expect(screen.queryByTestId("avatar-flipper")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Select" }));
    expect(toggle).toHaveBeenCalledWith(expect.objectContaining({ uid: 7 }), false);
  });

  it("wider layouts show none by default, and the avatar when switched on (both densities)", () => {
    const { unmount } = row();
    expect(screen.queryByTestId("sender-avatar")).toBeNull();
    unmount();
    const comfortable = row({ showAvatar: true });
    expect(screen.getByTestId("avatar-toggle").className).toContain("size-9");
    comfortable.unmount();
    row({ showAvatar: true, density: "compact" });
    expect(screen.getByTestId("avatar-toggle").className).toContain("size-6");
  });

  it("the image covers the letter, and the letter shows again when it fails to load", () => {
    senderImage.value = "/api/avatars/img/abc?v=1";
    try {
      row({ showAvatar: true });
      const img = screen.getByTestId("sender-image") as HTMLImageElement;
      expect(img.getAttribute("src")).toBe("/api/avatars/img/abc?v=1");
      expect(screen.getByText("S")).toBeTruthy();
      fireEvent.error(img);
      expect(screen.queryByTestId("sender-image")).toBeNull();
    } finally {
      senderImage.value = undefined;
    }
  });
});

describe("selecting on a phone flips the circle", () => {
  it("shows the check on the back when selected and flips back when deselected", () => {
    senderImage.value = "/api/avatars/img/abc?v=1";
    try {
      const { rerender } = row({ mobile: true, bulkSelectMode: true });
      const flipper = screen.getByTestId("avatar-flipper");
      expect(flipper.dataset.flipped).toBe("false");
      expect(flipper.className).not.toContain("rotateY(180deg)");
      expect(flipper.className).toContain("transition-transform");
      // The image is on the front; no 3D and no back face until it turns (a 3D
      // layer per row made fast scrolling flash black).
      expect(screen.getByTestId("sender-image")).toBeTruthy();
      expect(screen.queryByTestId("avatar-check")).toBeNull();
      expect(flipper.className).not.toContain("preserve-3d");

      const props = {
        message,
        isSelected: false,
        density: "comfortable" as const,
        onClick: vi.fn(),
        bulkSelectMode: true,
        onBulkToggle: vi.fn(),
        effectiveAnimationMode: "medium" as const,
        mobile: true,
      };
      rerender(<MessageListItem {...props} isBulkSelected />);
      expect(screen.getByTestId("avatar-flipper").dataset.flipped).toBe("true");
      expect(screen.getByTestId("avatar-flipper").className).toContain("[transform:rotateY(180deg)]");
      expect(screen.getByTestId("avatar-flipper").className).toContain("preserve-3d");
      expect(screen.getByTestId("avatar-check").querySelector("svg")).toBeTruthy();
      expect(screen.getByRole("button", { name: "Deselect" }).getAttribute("aria-pressed")).toBe("true");

      vi.useFakeTimers();
      rerender(<MessageListItem {...props} isBulkSelected={false} />);
      expect(screen.getByTestId("avatar-flipper").dataset.flipped).toBe("false");
      // The back face stays while it turns back, then the 3D goes.
      expect(screen.getByTestId("avatar-check")).toBeTruthy();
      act(() => vi.advanceTimersByTime(1000));
      expect(screen.queryByTestId("avatar-check")).toBeNull();
      expect(screen.getByTestId("avatar-flipper").className).not.toContain("preserve-3d");
      vi.useRealTimers();
    } finally {
      senderImage.value = undefined;
    }
  });

  it("with animations off it turns at once", () => {
    row({ mobile: true, bulkSelectMode: true, isBulkSelected: true, effectiveAnimationMode: "off" });
    const flipper = screen.getByTestId("avatar-flipper");
    expect(flipper.dataset.flipped).toBe("true");
    expect(flipper.className).not.toContain("transition-transform");
  });
});

const swipe: RowSwipe = {
  right: "archive",
  left: "delete",
  folders: { archive: "Archive", trash: "Trash", spam: "Junk", snoozed: "Snoozed" },
  reducedMotion: false,
  onAction: vi.fn(),
};

function baseProps(): React.ComponentProps<typeof MessageListItem> {
  return {
    message,
    isSelected: false,
    density: "comfortable",
    onClick: vi.fn(),
    bulkSelectMode: false,
    isBulkSelected: false,
    onBulkToggle: vi.fn(),
    effectiveAnimationMode: "medium",
  };
}

describe("the first and the last selection flip too", () => {
  it("entering and leaving selection mode on a phone keeps the same circle, so it turns", () => {
    const props = { ...baseProps(), mobile: true, swipe };
    const { rerender } = render(<MessageListItem {...props} />);
    const flipper = screen.getByTestId("avatar-flipper");
    expect(flipper.dataset.flipped).toBe("false");

    // The first selection starts selection mode (no swiping then).
    rerender(<MessageListItem {...props} bulkSelectMode isBulkSelected />);
    const selected = screen.getByTestId("avatar-flipper");
    expect(selected).toBe(flipper);
    expect(selected.dataset.flipped).toBe("true");
    expect(selected.className).toContain("transition-transform");

    // Deselecting the last one ends it; the circle turns back in place.
    rerender(<MessageListItem {...props} />);
    expect(screen.getByTestId("avatar-flipper")).toBe(flipper);
    expect(flipper.dataset.flipped).toBe("false");
  });

  it("the same holds in the wider layouts", () => {
    for (const density of ["comfortable", "compact"] as const) {
      const props = { ...baseProps(), density, showAvatar: true };
      const { rerender, unmount } = render(<MessageListItem {...props} />);
      const flipper = screen.getByTestId("avatar-flipper");
      rerender(<MessageListItem {...props} bulkSelectMode isBulkSelected />);
      expect(screen.getByTestId("avatar-flipper")).toBe(flipper);
      expect(flipper.dataset.flipped).toBe("true");
      expect(flipper.className).toContain("transition-transform");
      unmount();
    }
  });
});

describe("the flip follows the animation setting", () => {
  it.each([
    ["subtle", "300ms"],
    ["medium", "400ms"],
    ["rich", "525ms"],
  ] as const)("%s: %s", (mode, duration) => {
    row({ mobile: true, effectiveAnimationMode: mode });
    const flipper = screen.getByTestId("avatar-flipper");
    expect(flipper.style.transitionDuration).toBe(duration);
    // Reduced motion in the system still turns it off.
    expect(flipper.className).toContain("motion-reduce:transition-none");
  });

  it("off: no transition", () => {
    row({ mobile: true, effectiveAnimationMode: "off" });
    const flipper = screen.getByTestId("avatar-flipper");
    expect(flipper.style.transitionDuration).toBe("");
    expect(flipper.className).not.toContain("transition-transform");
  });
});

describe("wider layouts: the circle selects", () => {
  it.each(["comfortable", "compact"] as const)("%s: a click toggles the selection without opening the message", (density) => {
    const toggle = vi.fn();
    const open = vi.fn();
    row({ density, showAvatar: true, onBulkToggle: toggle, onClick: open });
    const button = screen.getByRole("button", { name: "Select" });
    expect(button.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(button);
    expect(toggle).toHaveBeenCalledWith(expect.objectContaining({ uid: 7 }), false);
    expect(open).not.toHaveBeenCalled();

    // Keyboard: Enter and Space on the circle stay with it (the row would open the message).
    fireEvent.keyDown(button, { key: "Enter" });
    fireEvent.keyDown(button, { key: " " });
    expect(open).not.toHaveBeenCalled();
  });

  it.each(["comfortable", "compact"] as const)("%s: in selection mode the check replaces the checkbox", (density) => {
    row({ density, showAvatar: true, bulkSelectMode: true, isBulkSelected: true });
    // One toggle only: the circle (showing its check), no separate checkbox.
    const toggles = screen.getAllByRole("button", { name: "Deselect" });
    expect(toggles).toHaveLength(1);
    expect(toggles[0].dataset.testid).toBe("avatar-toggle");
    expect(screen.getByTestId("avatar-flipper").dataset.flipped).toBe("true");
  });

  it("without circles the checkbox stays", () => {
    row({ bulkSelectMode: true, isBulkSelected: true });
    expect(screen.queryByTestId("avatar-toggle")).toBeNull();
    expect(screen.getByRole("checkbox", { name: "Deselect" }).getAttribute("aria-checked")).toBe("true");
  });

  it.each(["comfortable", "compact"] as const)("%s: the circle shows a faint check on hover and explains how to select more", (density) => {
    row({ density, showAvatar: true });
    const button = screen.getByRole("button", { name: "Select" });
    expect(button.getAttribute("title")).toBe("Select (Ctrl-click or Shift-click for more)");
    const hint = screen.getByTestId("avatar-hover-check");
    expect(hint.className).toContain("opacity-0");
    expect(hint.className).toContain("group-hover/row:opacity-60");
    expect(hint.className).toContain("group-hover/avatar:opacity-100");
    expect(screen.getByTestId(`avatar-toggle`).closest("[role=row]")?.className).toContain("group/row");
  });

  it("the circle passes Shift on for a range", () => {
    const toggle = vi.fn();
    row({ showAvatar: true, onBulkToggle: toggle });
    fireEvent.click(screen.getByRole("button", { name: "Select" }), { shiftKey: true });
    expect(toggle).toHaveBeenCalledWith(expect.objectContaining({ uid: 7 }), true);
  });
});

describe("wider layouts without circles: a checkbox on every row", () => {
  it.each(["comfortable", "compact"] as const)("%s: always there at the left edge, before selection mode", (density) => {
    const toggle = vi.fn();
    const open = vi.fn();
    row({ density, onBulkToggle: toggle, onClick: open });
    const box = screen.getByRole("checkbox", { name: "Select" });
    expect(box.getAttribute("aria-checked")).toBe("false");
    expect(box.getAttribute("title")).toBe("Select (Ctrl-click or Shift-click for more)");
    // The first control in the row.
    expect(box.closest("[role=row]")?.querySelector("button")).toBe(box);
    // The unread dot is still there next to it.
    expect(screen.getByRole("button", { name: "Mark as unread" })).toBeTruthy();

    fireEvent.click(box);
    expect(toggle).toHaveBeenLastCalledWith(expect.objectContaining({ uid: 7 }), false);
    fireEvent.click(box, { shiftKey: true });
    expect(toggle).toHaveBeenLastCalledWith(expect.objectContaining({ uid: 7 }), true);
    fireEvent.keyDown(box, { key: "Enter" });
    expect(open).not.toHaveBeenCalled();
  });

  it("a selected row's box is checked", () => {
    row({ density: "compact", bulkSelectMode: true, isBulkSelected: true });
    expect(screen.getByRole("checkbox", { name: "Deselect" }).getAttribute("aria-checked")).toBe("true");
  });

  it("phones get no tooltip", () => {
    // Phones use their own layout in either density; its select box is a plain button.
    row({ mobile: true, density: "compact", showAvatar: false });
    expect(screen.queryByRole("checkbox", { name: "Select" })).toBeNull();
    expect(screen.getByRole("button", { name: "Select" }).getAttribute("title")).toBeNull();
  });
});
