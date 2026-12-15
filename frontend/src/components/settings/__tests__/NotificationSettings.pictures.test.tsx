import { fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
  prefs: { enabled: true, sound: true, folders: ["INBOX"] } as Record<string, unknown>,
  mutate: vi.fn(),
}));

vi.mock("@/hooks/useNotificationPreferences", () => ({
  useNotificationPreferences: () => ({ data: h.prefs, isLoading: false }),
  useUpdateNotificationPreferences: () => ({ mutate: h.mutate }),
}));
vi.mock("@/hooks/useFolders", () => ({ useFolders: () => ({ data: { folders: [{ name: "INBOX" }] } }) }));
vi.mock("@/hooks/useNotifications", () => ({ useNotifications: () => ({ permission: "granted", requestPermission: vi.fn() }) }));
vi.mock("@/hooks/useQuietHours", () => ({ useQuietHours: () => ({ prefs: { enabled: false, start: "22:00", end: "08:00" }, update: vi.fn() }) }));
vi.mock("@/hooks/useSessions", () => ({ usePushDevices: () => ({ data: [], isLoading: false }) }));
vi.mock("@/hooks/usePgp", () => ({ useServerCapability: () => true }));
vi.mock("@/lib/api", () => ({ apiPost: vi.fn(), apiDelete: vi.fn() }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

import { NotificationSettings } from "../NotificationSettings";

const renderIt = () => render(<QueryClientProvider client={new QueryClient()}><NotificationSettings /></QueryClientProvider>);

beforeEach(() => {
  h.prefs = { enabled: true, sound: true, folders: ["INBOX"] };
  h.mutate.mockReset();
});

describe("Show pictures in notifications", () => {
  it("is on when the server does not say (the default) and turns off", () => {
    renderIt();
    const toggle = screen.getByRole("switch", { name: "Show pictures in notifications" });
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    fireEvent.click(toggle);
    expect(h.mutate).toHaveBeenCalledWith({ pictures: false }, expect.anything());
  });

  it("shows the server's setting", () => {
    h.prefs = { ...h.prefs, pictures: false };
    renderIt();
    expect(screen.getByRole("switch", { name: "Show pictures in notifications" }).getAttribute("aria-checked")).toBe("false");
  });
});
