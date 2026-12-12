import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { useUiStore } from "@/stores/useUiStore";
import { useUrlSync } from "../useUrlSync";

const reset = () =>
  act(() => {
    const s = useUiStore.getState();
    s.setViewMode("mail");
    s.setActiveFolder("INBOX");
    s.clearSearch();
    s.setSettingsTab("");
  });

describe("useUrlSync", () => {
  beforeEach(() => {
    reset();
    window.history.replaceState(null, "", "/mail");
  });
  afterEach(reset);

  it("restores the view from the URL on load", () => {
    window.history.replaceState(null, "", "/mail#/mail/Archive/42?q=faktura");
    renderHook(() => useUrlSync());
    const s = useUiStore.getState();
    expect(s.activeFolder).toBe("Archive");
    expect(s.selectedMessageUid).toBe(42);
    expect(s.searchQuery).toBe("faktura");
    expect(s.searchActive).toBe(true);
  });

  it("writes navigation to the URL and goes back with popstate", () => {
    renderHook(() => useUrlSync());
    expect(window.location.hash).toBe("#/mail/INBOX");

    act(() => useUiStore.getState().setActiveFolder("Receipts"));
    act(() => useUiStore.getState().selectMessage(7));
    expect(window.location.hash).toBe("#/mail/Receipts/7");

    // Back: the browser restores the previous URL and fires popstate.
    act(() => {
      window.history.replaceState(null, "", "/mail#/mail/Receipts");
      window.dispatchEvent(new PopStateEvent("popstate"));
    });
    expect(useUiStore.getState().selectedMessageUid).toBeNull();
    expect(useUiStore.getState().activeFolder).toBe("Receipts");

    act(() => {
      useUiStore.getState().setViewMode("settings");
      useUiStore.getState().setSettingsTab("filters");
    });
    expect(window.location.hash).toBe("#/settings/filters");
  });

  it("restores and navigates years of the archive", () => {
    window.history.replaceState(null, "", "/mail#/mail/Archive?year=2024");
    renderHook(() => useUrlSync());
    expect(useUiStore.getState().activeFolder).toBe("Archive");
    expect(useUiStore.getState().activeYear).toBe(2024);
    expect(window.location.hash).toBe("#/mail/Archive?year=2024");

    act(() => useUiStore.getState().setActiveYear("Archive", 2023));
    expect(window.location.hash).toBe("#/mail/Archive?year=2023");
    act(() => useUiStore.getState().selectMessage(5));
    expect(window.location.hash).toBe("#/mail/Archive/5?year=2023");
    act(() => useUiStore.getState().setActiveFolder("Archive"));
    expect(window.location.hash).toBe("#/mail/Archive");
    expect(useUiStore.getState().activeYear).toBeNull();

    // Back to the year.
    act(() => {
      window.history.replaceState(null, "", "/mail#/mail/Archive?year=2023");
      window.dispatchEvent(new PopStateEvent("popstate"));
    });
    expect(useUiStore.getState().activeYear).toBe(2023);
    expect(useUiStore.getState().activeFolder).toBe("Archive");
  });

  it("sends old settings links to where the settings moved", () => {
    window.history.replaceState(null, "", "/mail#/settings/display");
    renderHook(() => useUrlSync());
    expect(useUiStore.getState().viewMode).toBe("settings");
    expect(useUiStore.getState().settingsTab).toBe("appearance");
    expect(window.location.hash).toBe("#/settings/appearance");

    // Also when such a link is followed later.
    act(() => {
      window.history.replaceState(null, "", "/mail#/settings/display");
      window.dispatchEvent(new PopStateEvent("popstate"));
    });
    expect(window.location.hash).toBe("#/settings/appearance");
  });

  it("goes back from a settings tab to the list of tabs", () => {
    window.history.replaceState(null, "", "/mail#/settings/security");
    renderHook(() => useUrlSync());
    expect(useUiStore.getState().settingsTab).toBe("security");
    act(() => {
      window.history.replaceState(null, "", "/mail#/settings");
      window.dispatchEvent(new PopStateEvent("popstate"));
    });
    expect(useUiStore.getState().settingsTab).toBe("");
  });

  it("typing a search replaces the entry instead of adding steps", () => {
    renderHook(() => useUrlSync());
    act(() => {
      useUiStore.getState().setSearchQuery("fak");
      useUiStore.getState().setSearchActive(true);
    });
    const length = window.history.length;
    act(() => useUiStore.getState().setSearchQuery("faktura"));
    expect(window.location.hash).toBe("#/mail/INBOX?q=faktura");
    expect(window.history.length).toBe(length);
  });

  it("an open contact is a step of its own: Back returns to the contact list, not the previous tab", () => {
    act(() => useUiStore.getState().setContact(null));
    renderHook(() => useUrlSync());
    act(() => useUiStore.getState().setViewMode("contacts"));
    expect(window.location.hash).toBe("#/contacts");
    const length = window.history.length;
    act(() => useUiStore.getState().setContact("c 1"));
    expect(window.location.hash).toBe("#/contacts/c%201");
    expect(window.history.length).toBe(length + 1);

    // Back (Android's back, the swipe or the browser's): the list, still in Contacts.
    act(() => {
      window.history.replaceState(null, "", "/mail#/contacts");
      window.dispatchEvent(new PopStateEvent("popstate"));
    });
    expect(useUiStore.getState().viewMode).toBe("contacts");
    expect(useUiStore.getState().contactId).toBeNull();

    // Forward again: the contact.
    act(() => {
      window.history.replaceState(null, "", "/mail#/contacts/c%201");
      window.dispatchEvent(new PopStateEvent("popstate"));
    });
    expect(useUiStore.getState().contactId).toBe("c 1");
    act(() => useUiStore.getState().setContact(null));
  });

  it("opens a contact from a deep link", () => {
    window.history.replaceState(null, "", "/mail#/contacts/abc");
    renderHook(() => useUrlSync());
    expect(useUiStore.getState().viewMode).toBe("contacts");
    expect(useUiStore.getState().contactId).toBe("abc");
    expect(window.location.hash).toBe("#/contacts/abc");
    act(() => useUiStore.getState().setContact(null));
  });
});
