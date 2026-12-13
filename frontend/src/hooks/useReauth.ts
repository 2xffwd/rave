"use client";

import { create, type StoreApi, type UseBoundStore } from "zustand";
import { apiPost } from "@/lib/api";
import { ApiRequestError } from "@/lib/apiErrors";
import { answerSecondFactor } from "@/lib/webauthn";
import type { SecondFactorAssertion, SecondFactorChallenge } from "@/types/mfa";

/**
 * Some routes want the password (and the second factor, when one is
 * enrolled) entered again within ten minutes: they answer 401
 * REAUTH_REQUIRED. `withReauth` then asks for it through a ReauthDialog
 * bound to the same store and retries once; calls failing together share
 * one dialog.
 */
export interface ReauthState {
  pending: Promise<boolean> | null;
  resolve: ((ok: boolean) => void) | null;
  ask: () => Promise<boolean>;
  finish: (ok: boolean) => void;
}

export type ReauthStore = UseBoundStore<StoreApi<ReauthState>>;

export function createReauthStore(): ReauthStore {
  return create<ReauthState>((set, get) => ({
    pending: null,
    resolve: null,
    ask: () => {
      const current = get().pending;
      if (current) return current;
      let resolve: (ok: boolean) => void = () => {};
      const pending = new Promise<boolean>((r) => {
        resolve = r;
      });
      set({ pending, resolve });
      return pending;
    },
    finish: (ok) => {
      get().resolve?.(ok);
      set({ pending: null, resolve: null });
    },
  }));
}

/** Run `fn`; on REAUTH_REQUIRED ask through `store` and, once confirmed, run it again. */
export async function withReauth<T>(store: ReauthStore, fn: () => Promise<T>): Promise<T> {
  try {
    return await fn();
  } catch (err) {
    if (err instanceof ApiRequestError && err.code === "REAUTH_REQUIRED" && (await store.getState().ask())) {
      return fn();
    }
    throw err;
  }
}

/** How a re-authentication is sent: the password and, optionally, a code or a passkey's answer. */
export type Reauthenticate = (password: string, totpCode?: string, passkey?: SecondFactorAssertion) => Promise<unknown>;

/** A re-authentication against `path` (`/admin/reauth` or `/mfa/reauth`). */
export function reauthAt(path: string): Reauthenticate {
  return (password, totpCode, passkey) =>
    apiPost<{ status: string }>(path, {
      password,
      ...(totpCode ? { totp_code: totpCode } : {}),
      ...(passkey ? { passkey_assertion: passkey } : {}),
    });
}

/**
 * The passkey's answer for a re-authentication: a second-factor passkey's,
 * or a passwordless one's when that is the account's only factor (the
 * server picks the challenge).
 */
export async function reauthPasskeyAnswer(): Promise<SecondFactorAssertion> {
  const challenge = await apiPost<SecondFactorChallenge>("/mfa/second-factor/challenge", {});
  return answerSecondFactor(challenge);
}

/** Settings → Security: enrolling or removing a factor, passkey-only. */
export const useSecurityReauthStore = createReauthStore();

export const reauthenticateSecurity = reauthAt("/mfa/reauth");

/** Settings → AI agents: giving a token more permissions (same re-authentication). */
export const useAgentsReauthStore = createReauthStore();

/** Settings → Webhooks: a new hook, a new address, more events, turning one on (same re-authentication). */
export const useWebhooksReauthStore = createReauthStore();

/** An app's OAuth consent that lets it send mail or chat messages (same re-authentication). */
export const useConsentReauthStore = createReauthStore();

export function securityCall<T>(fn: () => Promise<T>): Promise<T> {
  return withReauth(useSecurityReauthStore, fn);
}
