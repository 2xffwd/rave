import { create } from "zustand";

/** Something shared to Rave (Android's share sheet, the Web Share Target): text and files. */
export interface SharedForChat {
  text: string;
  files: File[];
}

/** A share as a note would keep it (Save to Notes): its title, text and link apart. */
export interface SharedNoteParts {
  title: string;
  text: string;
  url: string;
}

/** Where else than a new mail a share can go now. */
export interface ShareWays {
  /** Chat is on and connected. */
  chat: boolean;
  /** Notes are on: the share as a note would keep it. */
  note: SharedNoteParts | null;
}

interface ChatShareState {
  /**
   * A share waiting for "New mail", "Send in chat…" or "Save to Notes";
   * `toMail` opens the new mail.
   */
  choice: (SharedForChat & ShareWays & { toMail: () => void }) | null;
  /** A share on its way to a chat's composer. */
  pending: (SharedForChat & { roomId: string }) | null;
  offer: (share: SharedForChat, toMail: () => void, ways?: ShareWays) => void;
  dismiss: () => void;
  /** Put the share in this room's composer (the room view takes it). */
  sendTo: (roomId: string) => void;
  /** The room view took it. */
  taken: () => void;
}

export const useChatShareStore = create<ChatShareState>((set, get) => ({
  choice: null,
  pending: null,
  offer: (share, toMail, ways = { chat: true, note: null }) => set({ choice: { ...share, ...ways, toMail } }),
  dismiss: () => set({ choice: null }),
  sendTo: (roomId) => {
    const c = get().choice;
    if (!c) return;
    set({ choice: null, pending: { roomId, text: c.text, files: c.files } });
  },
  taken: () => set({ pending: null }),
}));
