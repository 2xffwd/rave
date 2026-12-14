import { afterEach, describe, expect, it, vi } from "vitest";
import { enrolFailedKey, prfSupport } from "../webauthn";

const original = Object.getOwnPropertyDescriptor(window, "PublicKeyCredential");
const originalCredentials = Object.getOwnPropertyDescriptor(navigator, "credentials");

/** A browser with WebAuthn whose getClientCapabilities is `caps` (absent when undefined). */
function browser(caps?: () => Promise<Record<string, boolean>>) {
  Object.defineProperty(window, "PublicKeyCredential", {
    configurable: true,
    value: caps ? { getClientCapabilities: caps } : {},
  });
  Object.defineProperty(navigator, "credentials", { configurable: true, value: {} });
}

afterEach(() => {
  if (original) Object.defineProperty(window, "PublicKeyCredential", original);
  else delete (window as unknown as Record<string, unknown>).PublicKeyCredential;
  if (originalCredentials) Object.defineProperty(navigator, "credentials", originalCredentials);
  else delete (navigator as unknown as Record<string, unknown>).credentials;
});

describe("prfSupport (PublicKeyCredential.getClientCapabilities)", () => {
  it("is unsupported only when the browser says extension:prf is false", async () => {
    browser(async () => ({ "extension:prf": false, conditionalGet: true }));
    expect(await prfSupport()).toBe("unsupported");
  });

  it("is supported when the browser says so", async () => {
    browser(async () => ({ "extension:prf": true }));
    expect(await prfSupport()).toBe("supported");
  });

  it("is unknown when the capability is not listed, the method is missing or fails", async () => {
    browser(async () => ({ conditionalGet: true }));
    expect(await prfSupport()).toBe("unknown");
    browser();
    expect(await prfSupport()).toBe("unknown");
    browser(vi.fn(async () => {
      throw new Error("not allowed");
    }));
    expect(await prfSupport()).toBe("unknown");
  });

  it("is unknown without WebAuthn", async () => {
    delete (window as unknown as Record<string, unknown>).PublicKeyCredential;
    expect(await prfSupport()).toBe("unknown");
  });
});

describe("enrolFailedKey", () => {
  afterEach(() => {
    delete (window as unknown as Record<string, unknown>).RaveNative;
  });

  it("is the browser's cancelled message outside the app", () => {
    expect(enrolFailedKey()).toBe("passkeyCancelled");
  });

  it("explains the way around in the Android app when Android refuses", () => {
    (window as unknown as Record<string, unknown>).RaveNative = { postMessage: () => {} };
    expect(enrolFailedKey()).toBe("passkeyFailedInApp");
    expect(enrolFailedKey(new DOMException("unknown", "NotReadableError"))).toBe("passkeyFailedInApp");
    expect(enrolFailedKey(new DOMException("rp", "SecurityError"))).toBe("passkeyFailedInApp");
  });

  it("is the plain message in the app when the person cancels or the passkey exists", () => {
    (window as unknown as Record<string, unknown>).RaveNative = { postMessage: () => {} };
    for (const name of ["NotAllowedError", "AbortError", "InvalidStateError"]) {
      expect(enrolFailedKey(new DOMException("x", name))).toBe("passkeyCancelled");
    }
  });
});
