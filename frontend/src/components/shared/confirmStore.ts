import { create } from "zustand";

/*
 * The questions asked with confirmDialog/choose, waiting for ConfirmDialogHost
 * (ConfirmDialog.tsx) to show them.
 */

/** One button of a question; its value is what the question's promise gives. */
export interface ChoiceButton<T> {
  value: T;
  label: string;
  /** Red: deletes, revokes, signs out… The dialog then starts on Cancel. */
  destructive?: boolean;
}

export interface ChooseOptions<T> {
  title?: string;
  /** The question. Without a title it is the dialog's heading. Line breaks show. */
  message: string;
  /** The buttons after Cancel, the main one last. */
  choices: ChoiceButton<T>[];
  /** Cancel's label (default "Cancel"); Cancel, Escape and a click outside give null. */
  cancelLabel?: string;
  /**
   * Withdraws the question (answered null, shown no more) when aborted: for
   * questions about something that can go away while they wait, such as an
   * editor that closed meanwhile.
   */
  signal?: AbortSignal;
}

export interface ConfirmOptions {
  title?: string;
  message: string;
  /** The yes button: name the action ("Delete", "Revoke"), default "OK". */
  confirmLabel?: string;
  cancelLabel?: string;
  /** A red yes button, and the dialog starts on Cancel. */
  destructive?: boolean;
}

export interface Request {
  id: number;
  options: ChooseOptions<unknown>;
  resolve: (value: unknown) => void;
}

interface ConfirmState {
  queue: Request[];
}

let nextId = 1;
export const useConfirmStore = create<ConfirmState>(() => ({ queue: [] }));

export function answer(id: number, value: unknown) {
  const request = useConfirmStore.getState().queue.find((r) => r.id === id);
  if (!request) return;
  useConfirmStore.setState((s) => ({ queue: s.queue.filter((r) => r.id !== id) }));
  request.resolve(value);
}

/**
 * Asks a question with several answers in Rave's own dialog (shown by
 * ConfirmDialogHost) and gives the chosen choice's value, or null when it was
 * cancelled. Questions asked while one is open wait their turn.
 */
export function choose<T>({ signal, ...options }: ChooseOptions<T>): Promise<T | null> {
  if (signal?.aborted) return Promise.resolve(null);
  return new Promise<T | null>((resolve) => {
    const id = nextId++;
    const withdraw = () => answer(id, null);
    const request: Request = {
      id,
      options: options as ChooseOptions<unknown>,
      resolve: (value: unknown) => {
        signal?.removeEventListener("abort", withdraw);
        resolve(value as T | null);
      },
    };
    signal?.addEventListener("abort", withdraw, { once: true });
    useConfirmStore.setState((s) => ({ queue: [...s.queue, request] }));
  });
}

/** Asks a yes/no question in Rave's own dialog instead of the browser's confirm(); true on yes. */
export async function confirmDialog({ confirmLabel, destructive, ...options }: ConfirmOptions): Promise<boolean> {
  const value = await choose({ ...options, choices: [{ value: true, label: confirmLabel ?? "", destructive }] });
  return value === true;
}

/**
 * `const confirm = useConfirm(); if (!(await confirm({ message }))) return;`
 * The function is the same on every render (no dependency to list).
 */
export function useConfirm(): typeof confirmDialog {
  return confirmDialog;
}

/** Cancels every open question (tests, between them; setup.ts imports only this file). */
export function cancelAllConfirms(): void {
  for (const r of useConfirmStore.getState().queue) answer(r.id, null);
}
