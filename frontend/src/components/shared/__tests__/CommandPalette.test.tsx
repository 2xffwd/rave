import { render, screen, fireEvent, act, renderHook } from "@testing-library/react";
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";

// The command palette (Ctrl/⌘+P): every command works from any view (it goes
// to the command's product first, lib/crossView), commands this server or
// account cannot run are left out, and each shows its key.

vi.mock("framer-motion", async () => {
  function AnimatePresence({ children }: { children: ReactNode }) {
    return <>{children}</>;
  }

  return {
    AnimatePresence,
    motion: {
      div: ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div>,
    },
  };
});

vi.mock("cmdk", () => {
  function CommandRoot({ children, onKeyDown }: { children: ReactNode; onKeyDown?: React.KeyboardEventHandler }) {
    return <div onKeyDown={onKeyDown}>{children}</div>;
  }

  const CommandInput = ({ onValueChange, ...props }: React.InputHTMLAttributes<HTMLInputElement> & { onValueChange?: (v: string) => void }) => (
    <input {...props} onChange={(e) => onValueChange?.(e.target.value)} />
  );
  CommandInput.displayName = "MockCommandInput";

  const CommandList = ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div>;
  CommandList.displayName = "MockCommandList";

  const CommandEmpty = ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div>;
  CommandEmpty.displayName = "MockCommandEmpty";

  const CommandGroup = ({ children, heading }: { children: ReactNode; heading?: string }) => (
    <div role="group" aria-label={heading}>
      {children}
    </div>
  );
  CommandGroup.displayName = "MockCommandGroup";

  // value and keywords are cmdk's filter's (paletteCommands' test below uses the real filter).
  const CommandItem = ({ children, onSelect, ...props }: React.HTMLAttributes<HTMLButtonElement> & { onSelect?: () => void; value?: string; keywords?: string[] }) => {
    const rest: Record<string, unknown> = { ...props };
    delete rest.value;
    delete rest.keywords;
    return (
      <button type="button" onClick={onSelect} {...rest}>
        {children}
      </button>
    );
  };
  CommandItem.displayName = "MockCommandItem";

  CommandRoot.Input = CommandInput;
  CommandRoot.List = CommandList;
  CommandRoot.Empty = CommandEmpty;
  CommandRoot.Group = CommandGroup;
  CommandRoot.Item = CommandItem;

  return { Command: CommandRoot };
});

const { env, markAllRead } = vi.hoisted(() => ({
  env: { files: false, chat: false, demo: false, editors: false, unread: 0 },
  markAllRead: { fn: (() => {}) as () => void },
}));

vi.mock("@/hooks/useDisplayPreferences", () => ({
  useUpdateDisplayPreferences: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useFiles", () => ({ useFilesEnabled: () => env.files }));
vi.mock("@/hooks/useNotebook", () => ({ useNotebookEnabled: () => false }));
vi.mock("@/hooks/useChat", () => ({ useChatConnected: () => env.chat }));
vi.mock("@/hooks/useEditor", () => ({ useEditFile: () => ({ editorOf: () => (env.editors ? {} : null) }) }));
vi.mock("@/components/shared/DemoLocked", () => ({ useDemo: () => env.demo }));
vi.mock("@/hooks/useSettingsRequirements", () => ({ useSettingsRequirements: () => () => false }));
vi.mock("@/components/shared/NavMarkRead", () => ({
  useMailNavBadge: () => ({
    unread: env.unread,
    label: "Mail",
    items: [{ key: "mark-all-read", label: "Mark all as read", icon: null, disabled: env.unread === 0, onSelect: () => markAllRead.fn() }],
    dialog: null,
  }),
}));
vi.mock("@/lib/motion/theme-spread", () => ({
  runThemeSpreadTransition: ({ applyTheme }: { applyTheme: () => void }) => applyTheme(),
}));

import { CommandPalette } from "../CommandPalette";
import { usePaletteCommands } from "../paletteCommands";
import { useViewActions } from "@/lib/crossView";
import { useUiStore } from "@/stores/useUiStore";
import { useCalendarStore } from "@/stores/useCalendarStore";
import { useChatNewStore } from "@/stores/useChatNewStore";
import { useComposeStore } from "@/stores/useComposeStore";
import { renderWithIntl, setTestLocale } from "@/test/intl";
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

/** Mail's search field: there only while Mail is shown, as in the app. */
function MailView() {
  const mail = useUiStore((s) => s.viewMode === "mail");
  return mail ? <input data-search-input aria-label="mail search" /> : null;
}

/** Contacts, Tasks and Files offer New (and Upload) only while they are shown. */
function ContactsView({ onNew }: { onNew: () => void }) {
  useViewActions({ "contacts.new": onNew });
  return null;
}
function TasksView({ onNew }: { onNew: () => void }) {
  useViewActions({ "tasks.new": onNew });
  return null;
}
function FilesView({ onNew, onUpload }: { onNew: () => void; onUpload: () => void }) {
  // As FilesPanel: only in a folder of My files.
  const inFolder = useUiStore((s) => s.filesPlace === null || /^\d+$/.test(s.filesPlace));
  useViewActions(inFolder ? { "files.newDocument": onNew, "files.upload": onUpload } : {});
  return null;
}
function Views({ onNewContact = () => {}, onNewTask = () => {}, onNewDocument = () => {}, onUpload = () => {} }) {
  const view = useUiStore((s) => s.viewMode);
  return (
    <>
      <MailView />
      {view === "contacts" && <ContactsView onNew={onNewContact} />}
      {view === "tasks" && <TasksView onNew={onNewTask} />}
      {view === "files" && <FilesView onNew={onNewDocument} onUpload={onUpload} />}
    </>
  );
}

const command = (name: string) => screen.getByRole("button", { name });
const settle = () => act(() => vi.advanceTimersByTime(200));
const reopen = () => act(() => useUiStore.getState().setCommandPaletteOpen(true));

describe("CommandPalette", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    Object.assign(env, { files: false, chat: false, demo: false, editors: false, unread: 0 });
    useUiStore.setState({
      commandPaletteOpen: true,
      viewMode: "mail",
      settingsTab: "",
      filesPlace: null,
      shortcutPreset: "gmail",
      globalSearchOpen: false,
      shortcutsOpen: false,
      searchActive: false,
    });
    useCalendarStore.getState().closeEventForm();
    useChatNewStore.getState().close();
  });

  afterEach(() => {
    vi.runOnlyPendingTimers();
    vi.useRealTimers();
  });

  it("Search mail from Calendar goes to Mail and focuses its search once it is there", () => {
    useUiStore.setState({ viewMode: "calendar" });
    render(
      <>
        <CommandPalette />
        <Views />
      </>,
    );
    expect(screen.queryByLabelText("mail search")).toBeNull();

    fireEvent.click(command("Search mail"));
    expect(useUiStore.getState().commandPaletteOpen).toBe(false);
    expect(useUiStore.getState().viewMode).toBe("mail");
    settle();

    expect(document.activeElement).toBe(screen.getByLabelText("mail search"));
    expect(useUiStore.getState().searchActive).toBe(false);
  });

  it("New event, New contact and New task run from any view", () => {
    const onNewContact = vi.fn();
    const onNewTask = vi.fn();
    render(
      <>
        <CommandPalette />
        <Views onNewContact={onNewContact} onNewTask={onNewTask} />
      </>,
    );

    fireEvent.click(command("New event"));
    expect(useUiStore.getState().viewMode).toBe("calendar");
    expect(useCalendarStore.getState().showEventForm).toBe(true);

    reopen();
    fireEvent.click(command("New contact"));
    // Contacts offers it once it is shown.
    expect(onNewContact).not.toHaveBeenCalled();
    settle();
    expect(useUiStore.getState().viewMode).toBe("contacts");
    expect(onNewContact).toHaveBeenCalledTimes(1);

    reopen();
    fireEvent.click(command("New task"));
    settle();
    expect(useUiStore.getState().viewMode).toBe("tasks");
    expect(onNewTask).toHaveBeenCalledTimes(1);
  });

  it("New document and Upload go to a folder of Files first, from the trash too", () => {
    Object.assign(env, { files: true, editors: true });
    useUiStore.setState({ viewMode: "chat", filesPlace: "trash" });
    const onNewDocument = vi.fn();
    const onUpload = vi.fn();
    render(
      <>
        <CommandPalette />
        <Views onNewDocument={onNewDocument} onUpload={onUpload} />
      </>,
    );
    fireEvent.click(command("New document"));
    settle();
    expect(useUiStore.getState()).toMatchObject({ viewMode: "files", filesPlace: null });
    expect(onNewDocument).toHaveBeenCalledTimes(1);

    reopen();
    fireEvent.click(command("Upload files"));
    settle();
    expect(onUpload).toHaveBeenCalledTimes(1);
  });

  it("New chat opens the new-chat dialog in Chat; Search everything opens the global search", () => {
    env.chat = true;
    useUiStore.setState({ viewMode: "settings" });
    render(<CommandPalette />);
    fireEvent.click(command("New chat"));
    expect(useUiStore.getState().viewMode).toBe("chat");
    expect(useChatNewStore.getState().dialog).toBe("new");

    reopen();
    fireEvent.click(command("Search everything"));
    expect(useUiStore.getState()).toMatchObject({ commandPaletteOpen: false, globalSearchOpen: true });
  });

  it("leaves out what this server or account cannot do", () => {
    const first = render(<CommandPalette />);
    // No Files, no chat, nothing unread.
    for (const name of ["Go to Files", "New document", "Upload files", "Go to Chat", "New chat", "Mark all mail as read"]) {
      expect(screen.queryByRole("button", { name }), name).toBeNull();
    }
    expect(command("Go to Calendar")).toBeTruthy();
    first.unmount();

    // Files without the editors: Upload, no New document.
    Object.assign(env, { files: true, chat: true, unread: 3 });
    const second = render(<CommandPalette />);
    expect(command("Go to Files")).toBeTruthy();
    expect(command("Upload files")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "New document" })).toBeNull();
    expect(command("Go to Chat")).toBeTruthy();
    expect(command("Mark all mail as read")).toBeTruthy();
    second.unmount();

    // The demo locks both.
    Object.assign(env, { editors: true, demo: true });
    render(<CommandPalette />);
    expect(command("Go to Files")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Upload files" })).toBeNull();
    expect(screen.queryByRole("button", { name: "New document" })).toBeNull();
  });

  it("Mark all mail as read asks first, as the Mail icon's menu does", () => {
    env.unread = 4;
    markAllRead.fn = vi.fn();
    render(<CommandPalette />);
    fireEvent.click(command("Mark all mail as read"));
    expect(markAllRead.fn).toHaveBeenCalledTimes(1);
    expect(useUiStore.getState().commandPaletteOpen).toBe(false);
  });

  it("shows Settings sections once something is typed, and opens them", () => {
    useUiStore.setState({ viewMode: "tasks" });
    render(<CommandPalette />);
    expect(screen.queryByRole("button", { name: "Settings › Accounts" })).toBeNull();
    fireEvent.change(screen.getByPlaceholderText("Type a command..."), { target: { value: "acc" } });
    fireEvent.click(command("Settings › Accounts"));
    expect(useUiStore.getState()).toMatchObject({ viewMode: "settings", settingsTab: "accounts" });
  });

  it("shows each command's key in the shortcut set in use", () => {
    const first = render(<CommandPalette />);
    expect(screen.getByTestId("command-goToInbox").querySelector("kbd")?.textContent).toBe("G I");
    expect(screen.getByTestId("command-newMail").querySelector("kbd")?.textContent).toBe("C");
    first.unmount();

    useUiStore.setState({ shortcutPreset: "off" });
    render(<CommandPalette />);
    expect(screen.getByTestId("command-goToInbox").querySelector("kbd")).toBeNull();
  });

  it("finds commands by their keywords, in the language shown and in English", async () => {
    const { defaultFilter } = await vi.importActual<typeof import("cmdk")>("cmdk");
    const best = (commands: { label: string; keywords: string[] }[], q: string) =>
      [...commands].sort((a, b) => defaultFilter(b.label, q, b.keywords) - defaultFilter(a.label, q, a.keywords))[0].label;

    setTestLocale("sv");
    const { result } = renderHook(() => usePaletteCommands({ toggleTheme: () => {}, dark: false }));
    const commands = result.current.commands;
    expect(best(commands, "inställningar konton")).toBe("Inställningar › Konton");
    expect(best(commands, "settings accounts")).toBe("Inställningar › Konton");
    expect(best(commands, "kalender möte")).toBe("Ny händelse");
    expect(best(commands, "dark")).toBe("Växla mörkt läge");
  });

  it("Ctrl+P in the palette closes it instead of printing", () => {
    render(<CommandPalette />);
    const event = new KeyboardEvent("keydown", { key: "p", ctrlKey: true, bubbles: true, cancelable: true });
    act(() => {
      screen.getByPlaceholderText("Type a command...").dispatchEvent(event);
    });
    expect(event.defaultPrevented).toBe(true);
    expect(useUiStore.getState().commandPaletteOpen).toBe(false);
  });

  it("New mail opens the composer", () => {
    const openCompose = vi.spyOn(useComposeStore.getState(), "openCompose").mockImplementation(() => {});
    render(<CommandPalette />);
    fireEvent.click(command("New mail"));
    expect(openCompose).toHaveBeenCalled();
    openCompose.mockRestore();
  });

  it("is a modal dialog named by its (hidden) title, focus trapped", async () => {
    render(<CommandPalette />);
    const dialog = screen.getByRole("dialog", { name: "Command palette" });
    expectModalDialog(dialog, { name: "Command palette" });
    expectFocusTrapped(dialog);
    // axe waits on real timers.
    vi.useRealTimers();
    await expectNoAxeViolations(dialog);
    vi.useFakeTimers();
  });

  it("shows its commands in Swedish", () => {
    renderWithIntl(<CommandPalette />, { locale: "sv" });
    expect(screen.getByPlaceholderText("Skriv ett kommando…")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Gå till Inkorgen" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Kortkommandon" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Ny uppgift" })).toBeTruthy();
  });
});
