"use client";

import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { apiPost, fetchAccounts } from "@/lib/api";
import { ApiRequestError } from "@/lib/apiErrors";
import { translate } from "@/lib/i18n";
import { textToHtml } from "@/lib/mailto";
import { getLayout } from "@/lib/layout";
import {
  attachmentToFile,
  clearPendingCompose,
  isAppHash,
  isNativeApp,
  onAppMessage,
  pendingCompose,
  postToApp,
  savePendingCompose,
  setNativeDeviceId,
  type ComposeRequest,
  type PushRegistration,
} from "@/lib/nativeBridge";
import { attachSharedFiles, openSharedContacts } from "@/hooks/useShareLaunch";
import { chatShareText, offerShare } from "@/lib/chatShare";
import { refreshOpenedView, signalResume } from "@/lib/mailResume";
import { useComposeStore } from "@/stores/useComposeStore";
import { useUiStore } from "@/stores/useUiStore";

const OPEN_LAYERS = ['[role="dialog"][data-state="open"]', '[role="alertdialog"][data-state="open"]', '[role="menu"][data-state="open"]'].join(",");

const isPhone = () => getLayout() === "phone";

/** The folder tree is open as a drawer over the list (phones and the compact desktop layout). */
function folderDrawerOpen(ui: ReturnType<typeof useUiStore.getState>): boolean {
  return ui.viewMode === "mail" && ui.mobilePanelView === "sidebar" && getLayout() !== "desktop";
}

/** Open dialogs, menus and the compose window, the top-most (last opened) last. */
function openLayers(): HTMLElement[] {
  return Array.from(document.querySelectorAll<HTMLElement>(OPEN_LAYERS));
}

/** Messages selected in the list (or the list in selection mode): Back ends it, as in Gmail. */
function selecting(ui: ReturnType<typeof useUiStore.getState>): boolean {
  return ui.viewMode === "mail" && (ui.selectedMessageUids.length > 0 || ui.bulkSelectMode);
}

/** Whether Back would close something in the page (see handleBack). */
export function canGoBack(): boolean {
  if (openLayers().length > 0 || useComposeStore.getState().isOpen) return true;
  const ui = useUiStore.getState();
  return folderDrawerOpen(ui) || selecting(ui) || ui.mobileSearchOpen || (isPhone() && ui.viewMode === "mail" && ui.selectedMessageUid !== null);
}

/**
 * The app's Back: close the top-most thing — a dialog or menu (as Escape
 * does, so compose saves its draft), the open message on phones (back to the
 * list, keeping any selection), the folder drawer, the selection, the search on phones. False when there is nothing to close.
 */
const COMPOSE_WINDOW = '[data-testid="compose-dialog-content-transition"]';

export function handleBack(): boolean {
  const layers = openLayers();
  const compose = useComposeStore.getState();
  // Compose itself (not a menu or dialog on top of it): save the draft and close,
  // as the close button does. Escape alone is not reliable here (focus, IME).
  const top = layers[layers.length - 1];
  if (compose.isOpen && (!top || top.matches(COMPOSE_WINDOW) || top.querySelector(COMPOSE_WINDOW))) {
    (compose.saveAndClose ?? compose.closeCompose)();
    return true;
  }
  if (layers.length > 0) {
    // Compose closes on Escape only while focus is in it.
    if (!top.contains(document.activeElement)) {
      if (!top.hasAttribute("tabindex")) top.setAttribute("tabindex", "-1");
      top.focus({ preventScroll: true });
    }
    top.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true }));
    return true;
  }
  const ui = useUiStore.getState();
  if (folderDrawerOpen(ui)) {
    ui.setMobilePanelView("list");
    return true;
  }
  // A message open on a phone (from a notification or a link while messages were
  // selected) closes first: back in the list the selection is still there.
  if (isPhone() && ui.viewMode === "mail" && ui.selectedMessageUid !== null && ui.mobilePanelView === "reading") {
    ui.selectMessage(null);
    return true;
  }
  if (selecting(ui)) {
    ui.clearBulkSelection();
    return true;
  }
  if (ui.mobileSearchOpen) {
    ui.setMobileSearchOpen(false);
    return true;
  }
  if (isPhone() && ui.viewMode === "mail" && ui.selectedMessageUid !== null) {
    ui.selectMessage(null);
    return true;
  }
  return false;
}

const joinAddresses = (s: string) =>
  s
    .split(/[,;]/)
    .map((a) => a.trim())
    .filter(Boolean)
    .join(", ");

function openCompose(req: ComposeRequest): void {
  useComposeStore.getState().openCompose();
  const { isHtml } = useComposeStore.getState();
  const [to, cc, bcc] = [joinAddresses(req.to), joinAddresses(req.cc), joinAddresses(req.bcc)];
  useComposeStore.setState({
    to,
    cc,
    bcc,
    showCc: cc !== "",
    showBcc: bcc !== "",
    subject: req.subject,
    body: req.body ? (isHtml ? textToHtml(req.body) : req.body) : "",
  });
}

/**
 * A new message the app asked for (mailto: or a share): opened once signed
 * in; until then it waits (through the login page).
 */
export function openPendingCompose(isCancelled: () => boolean = () => false): void {
  if (pendingCompose() === null) return;
  fetchAccounts()
    .then(async (data) => {
      if (isCancelled() || data.accounts.length === 0) return;
      const req = pendingCompose();
      if (req === null) return;
      clearPendingCompose();
      const files = req.attachments.map(attachmentToFile).filter((f): f is File => f !== null);
      // Contact cards shared from the phone's contacts app go to Contacts.
      if (req.share && (await openSharedContacts({ text: req.body, files }))) return;
      const toMail = async () => {
        openCompose(req);
        if (files.length > 0) {
          try {
            await attachSharedFiles(files);
          } catch (e) {
            toast.error(translate("compose.toast")("uploadFailed", { error: e instanceof Error ? e.message : String(e) }));
          }
        }
      };
      // A share (not a mailto: link) may go to a chat instead.
      if (req.share) await offerShare({ text: chatShareText(req.subject, req.body), files }, () => void toMail(), { title: req.subject, text: req.body, url: "" });
      else await toMail();
    })
    .catch(() => {
      // Not signed in: the layout goes to the login page; the message waits.
    });
}

async function register(r: PushRegistration): Promise<void> {
  try {
    const { device_id, push_ref, p256dh, auth, name } = r;
    await apiPost<{ id: string }>("/push/native", { device_id, push_ref, p256dh, auth, name, platform: "android" });
    setNativeDeviceId(r.device_id);
    postToApp({ type: "push-registered", ok: true });
  } catch (e) {
    postToApp({ type: "push-registered", ok: false, error: registrationError(e) });
  }
}

const REF_ERROR = /\b(invalid_ref|unknown_ref)\b/;

/**
 * The error for `push-registered`. When the relay rejected the ref
 * (`invalid_ref`, `unknown_ref`) the server's own message carries that code as
 * a whole word, and it is passed on as is (never a translation), so the app
 * registers a fresh token.
 */
function registrationError(e: unknown): string {
  if (e instanceof ApiRequestError && e.serverMessage && REF_ERROR.test(e.serverMessage)) return e.serverMessage;
  return e instanceof Error ? e.message : String(e);
}

/** Talk to the Android app (see lib/nativeBridge). Mounted once, also on the login page. */
export function useNativeBridge(): void {
  const qc = useQueryClient();
  useEffect(() => {
    if (!isNativeApp()) return;
    const off = onAppMessage((m) => {
      switch (m.type) {
        case "push-registration":
          void register(m).then(() => qc.invalidateQueries({ queryKey: ["push-devices"] }));
          break;
        case "compose": {
          savePendingCompose({ to: m.to, cc: m.cc, bcc: m.bcc, subject: m.subject, body: m.body, attachments: m.attachments, ...(m.share ? { share: true } : {}) });
          openPendingCompose();
          break;
        }
        case "open":
          if (isAppHash(m.hash)) {
            refreshOpenedView(qc, m.hash);
            window.location.hash = m.hash;
          }
          break;
        case "resume":
          signalResume();
          break;
        case "back":
          postToApp({ type: "back-result", handled: handleBack() });
          break;
      }
    });

    // Back is needed ahead of time (predictive back): tell the app when it changes.
    let last: boolean | null = null;
    let scheduled = false;
    const report = () => {
      scheduled = false;
      const value = canGoBack();
      if (value === last) return;
      last = value;
      postToApp({ type: "can-go-back", value });
    };
    const schedule = () => {
      if (scheduled) return;
      scheduled = true;
      queueMicrotask(report);
    };
    const observer = new MutationObserver(schedule);
    observer.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["data-state"] });
    const offUi = useUiStore.subscribe(schedule);
    const offCompose = useComposeStore.subscribe(schedule);
    window.addEventListener("resize", schedule);

    postToApp({ type: "ready" });
    report();

    return () => {
      off();
      observer.disconnect();
      offUi();
      offCompose();
      window.removeEventListener("resize", schedule);
    };
  }, [qc]);
}

/** Open a new message the app asked for once the mail view is up (signed in). */
export function useNativeCompose(): void {
  useEffect(() => {
    let cancelled = false;
    openPendingCompose(() => cancelled);
    return () => {
      cancelled = true;
    };
  }, []);
}
