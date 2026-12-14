/**
 * WebAuthn in the browser: the server's options (binary fields base64url)
 * to what `navigator.credentials` takes, its answers back to JSON, and what
 * the browser says it can do.
 *
 * Two kinds of passkey (see docs/features.md):
 * - passwordless sign-in: needs the PRF extension, whose output unwraps the
 *   mail password on the server;
 * - two-step verification after the password: any authenticator, no PRF.
 */
import type {
  PasskeyAssertionResponse,
  PasskeyCreationCredential,
  PasskeyPublicKeyCreationOptions,
  PasskeyPublicKeyRequestOptions,
  SecondFactorAssertion,
  SecondFactorChallenge,
} from "@/types/mfa";
import { isNativeApp } from "@/lib/nativeBridge";

export function base64urlToBuffer(b64: string): ArrayBuffer {
  const padded = b64.padEnd(b64.length + ((4 - (b64.length % 4)) % 4), "=");
  const binary = atob(padded.replace(/-/g, "+").replace(/_/g, "/"));
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes.buffer;
}

export function bufferToBase64url(buf: ArrayBuffer): string {
  const bytes = new Uint8Array(buf);
  let s = "";
  for (let i = 0; i < bytes.length; i++) s += String.fromCharCode(bytes[i]);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=/g, "");
}

/**
 * The `settings.security` message for a passkey enrolment the browser did not
 * complete, from what `navigator.credentials.create` threw. In the Android
 * app a refusal by Android ("Passkeys not supported for this app": it could
 * not check the server's assetlinks.json) gets a message that says what to
 * do instead. The person pressing Cancel (NotAllowedError), a timeout or
 * abort, and a passkey already there for this account (InvalidStateError)
 * are not that, and get the plain message.
 */
export function enrolFailedKey(err?: unknown): "passkeyCancelled" | "passkeyFailedInApp" {
  if (!isNativeApp()) return "passkeyCancelled";
  const name = (err as { name?: unknown } | null | undefined)?.name;
  const plain = ["NotAllowedError", "AbortError", "InvalidStateError"];
  return typeof name === "string" && plain.includes(name) ? "passkeyCancelled" : "passkeyFailedInApp";
}

/** Whether this browser has WebAuthn at all. */
export function webauthnAvailable(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof navigator.credentials !== "undefined" &&
    typeof window.PublicKeyCredential !== "undefined"
  );
}

/**
 * Whether the browser says it can return a PRF result (needed for
 * passwordless passkeys): from `PublicKeyCredential.getClientCapabilities()`
 * (WebAuthn Level 3), "unknown" where the browser does not have it or does
 * not mention `extension:prf`. Only a plain `false` is "unsupported": the
 * password manager answering the ceremony may still differ from the browser,
 * so an unknown capability never blocks.
 */
export async function prfSupport(): Promise<"supported" | "unsupported" | "unknown"> {
  if (!webauthnAvailable()) return "unknown";
  const pkc = window.PublicKeyCredential as unknown as {
    getClientCapabilities?: () => Promise<Record<string, boolean | undefined>>;
  };
  if (typeof pkc.getClientCapabilities !== "function") return "unknown";
  try {
    const caps = await pkc.getClientCapabilities();
    const prf = caps?.["extension:prf"];
    return prf === true ? "supported" : prf === false ? "unsupported" : "unknown";
  } catch {
    return "unknown";
  }
}

// PRF salts arrive base64url-encoded; WebAuthn expects them as binary.
function prepareCreationExtensions(
  ext: Record<string, unknown> | undefined,
): AuthenticationExtensionsClientInputs | undefined {
  const prf = ext?.prf as { eval?: { first: string } } | undefined;
  if (!prf?.eval) return ext as AuthenticationExtensionsClientInputs | undefined;
  return {
    ...ext,
    prf: { eval: { first: base64urlToBuffer(prf.eval.first) } },
  } as AuthenticationExtensionsClientInputs;
}

export function prepareCreationOptions(opts: PasskeyPublicKeyCreationOptions): PublicKeyCredentialCreationOptions {
  return {
    challenge: base64urlToBuffer(opts.challenge),
    rp: opts.rp,
    user: {
      id: base64urlToBuffer(opts.user.id),
      name: opts.user.name,
      displayName: opts.user.displayName,
    },
    pubKeyCredParams: opts.pubKeyCredParams.map((p) => ({
      type: p.type as PublicKeyCredentialType,
      alg: p.alg,
    })),
    timeout: opts.timeout,
    excludeCredentials: (opts.excludeCredentials ?? []).map((c) => ({
      type: c.type as PublicKeyCredentialType,
      id: base64urlToBuffer(c.id),
    })),
    authenticatorSelection: opts.authenticatorSelection as AuthenticatorSelectionCriteria | undefined,
    attestation: opts.attestation as AttestationConveyancePreference | undefined,
    extensions: prepareCreationExtensions(opts.extensions),
  };
}

function prfResults(cred: PublicKeyCredential) {
  const ext = cred.getClientExtensionResults() as { prf?: { results?: { first?: ArrayBuffer } } };
  return ext.prf
    ? {
        results: ext.prf.results
          ? { first: ext.prf.results.first ? bufferToBase64url(ext.prf.results.first) : undefined }
          : undefined,
      }
    : undefined;
}

export function serializeCreationCredential(cred: PublicKeyCredential): PasskeyCreationCredential {
  const attestation = cred.response as AuthenticatorAttestationResponse;
  const transports = typeof attestation.getTransports === "function" ? attestation.getTransports() : undefined;
  return {
    id: cred.id,
    rawId: bufferToBase64url(cred.rawId),
    type: cred.type,
    response: {
      clientDataJSON: bufferToBase64url(attestation.clientDataJSON),
      attestationObject: bufferToBase64url(attestation.attestationObject),
      ...(transports ? { transports } : {}),
    },
    clientExtensionResults: { prf: prfResults(cred) },
  };
}

// Per-credential PRF salts for a passwordless sign-in; nothing else is passed on.
function prepareRequestExtensions(
  ext: Record<string, unknown> | undefined,
): AuthenticationExtensionsClientInputs | undefined {
  const prf = ext?.prf as { evalByCredential?: Record<string, { first: string }> } | undefined;
  if (!prf?.evalByCredential) return undefined;
  const byCred: Record<string, { first: ArrayBuffer }> = {};
  for (const [credId, values] of Object.entries(prf.evalByCredential)) {
    byCred[credId] = { first: base64urlToBuffer(values.first) };
  }
  return { prf: { evalByCredential: byCred } } as AuthenticationExtensionsClientInputs;
}

export function prepareRequestOptions(opts: PasskeyPublicKeyRequestOptions): PublicKeyCredentialRequestOptions {
  return {
    challenge: base64urlToBuffer(opts.challenge),
    timeout: opts.timeout,
    rpId: opts.rpId,
    allowCredentials: (opts.allowCredentials ?? []).map((c) => ({
      type: c.type as PublicKeyCredentialType,
      id: base64urlToBuffer(c.id),
    })),
    userVerification: (opts.userVerification as UserVerificationRequirement) ?? "required",
    extensions: prepareRequestExtensions(opts.extensions),
  };
}

export function serializeAssertion(cred: PublicKeyCredential): PasskeyAssertionResponse {
  const assertion = cred.response as AuthenticatorAssertionResponse;
  return {
    id: cred.id,
    rawId: bufferToBase64url(cred.rawId),
    type: cred.type,
    response: {
      authenticatorData: bufferToBase64url(assertion.authenticatorData),
      clientDataJSON: bufferToBase64url(assertion.clientDataJSON),
      signature: bufferToBase64url(assertion.signature),
      userHandle: assertion.userHandle ? bufferToBase64url(assertion.userHandle) : null,
    },
    clientExtensionResults: { prf: prfResults(cred) },
  };
}

/**
 * Answer a second-factor challenge (from the sign-in's `mfa_required`
 * answer, or `/mfa/second-factor/challenge`) with a passkey. Throws when the
 * browser or the person cancels, or no passkey answers.
 */
export async function answerSecondFactor(
  challenge: SecondFactorChallenge,
  signal?: AbortSignal,
): Promise<SecondFactorAssertion> {
  const cred = (await navigator.credentials.get({
    publicKey: prepareRequestOptions(challenge.options.publicKey),
    signal,
  })) as PublicKeyCredential | null;
  if (!cred) throw new Error("No passkey answered");
  return {
    nonce: challenge.nonce,
    credential: serializeAssertion(cred) as unknown as Record<string, unknown>,
  };
}
