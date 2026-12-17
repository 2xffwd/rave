/**
 * Something shared to Rave can go to a chat or into Notes as well as to a
 * new mail: when chat or Notes is on, the person chooses
 * (components/chat/ShareToChat); otherwise it opens a new mail as before.
 */
import { apiGet } from "@/lib/api";
import { chatIsOn } from "@/hooks/useChat";
import { useChatShareStore, type SharedForChat, type SharedNoteParts } from "@/stores/useChatShareStore";
import type { ChatState } from "@/types/chat";
import type { HealthResponse } from "@/types/pgp";

async function chatAvailable(): Promise<boolean> {
  try {
    return chatIsOn(await apiGet<ChatState>("/chat/state"));
  } catch {
    return false;
  }
}

/** Notes are on on this server (capability `notebook`). */
async function notesAvailable(): Promise<boolean> {
  try {
    return (await apiGet<HealthResponse>("/health")).capabilities.includes("notebook");
  } catch {
    return false;
  }
}

/** A share's text for a chat message: the title (unless the text already has it), the text, the link. */
export function chatShareText(title: string, text: string, url = ""): string {
  const parts: string[] = [];
  const t = title.trim();
  const body = text.trim();
  const link = url.trim();
  if (t && !body.includes(t) && !link.includes(t)) parts.push(t);
  if (body) parts.push(body);
  if (link && !body.includes(link)) parts.push(link);
  return parts.join("\n");
}

/**
 * Offer the choice "New mail" / "Send in chat…" / "Save to Notes" (`note`:
 * the share as a note keeps it) when chat or Notes is on, else open the
 * mail right away.
 */
export async function offerShare(share: SharedForChat, toMail: () => void, note?: SharedNoteParts): Promise<void> {
  const [chat, notes] = await Promise.all([chatAvailable(), note ? notesAvailable() : Promise.resolve(false)]);
  if (chat || notes) useChatShareStore.getState().offer(share, toMail, { chat, note: notes && note ? note : null });
  else toMail();
}
