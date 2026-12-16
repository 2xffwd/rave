/** Optional capability flags exposed by the server's health endpoint. */
export type ServerCapability =
  | 'pgp'
  | 'password_change'
  | 'image_proxy'
  | 'fetch_accounts'
  | 'identity_smtp'
  | 'smtp_default'
  | 'admin'
  | 'native_push'
  | 'office_preview'
  | 'heic_preview'
  | 'calendar_subscriptions'
  | 'calendar_caldav'
  | 'mcp'
  | 'mcp_oauth'
  | 'webhooks'
  | 'avatars'
  | 'demo'
  | 'files'
  | 'files_webdav'
  | 'office_editor'
  | 'video_thumbs'
  | 'psd_preview'
  | 'jp2_preview'
  | 'immich'
  | 'files_public_links'
  | 'files_sharing'
  | 'notebook';

/** Response shape of `GET /api/health`. */
export type HealthResponse = {
  status: string;
  capabilities: ServerCapability[];
  /** The demo banner's "About Rave" link (DEMO_HOME_URL), in demo mode only. */
  demo_home_url?: string;
  /** Where the editors' bridge page is served (OFFICE_EDITOR_URL), when the editors are on. */
  office_editor_url?: string;
};

/** A stored PGP key summary returned by the list endpoint (no private key material). */
export type PgpKeySummary = {
  id: string;
  identity_id: number | null;
  fingerprint: string;
  public_key: string;
  created_at: number;
};

/** A full PGP key record including the passphrase-protected private key blob. */
export type PgpKeyRecord = PgpKeySummary & {
  private_key_enc: string;
};

// Generated from the Rust backend (backend/src/imap/types.rs) via ts-rs.
// Regenerate with `cargo test --features ts-export` in backend/.
export type { PgpMessageStatus } from "./generated/PgpMessageStatus";
export type { PgpStatusKind } from "./generated/PgpStatusKind";

/** PGP parameters included in an outbound send request. */
export type PgpSendRequest = {
  mode: 'sign' | 'encrypt';
  signature: string | null;
  ciphertext: string | null;
  micalg: string;
  /** Sign: the signed first MIME part, sent byte for byte (RFC 3156). */
  signed_part: string | null;
};

/** WKD key discovery response from the backend proxy. */
export type WkdLookupResponse = {
  found: boolean;
  /** Armored public key text or base64-encoded binary key data. */
  public_key: string | null;
};

/** Result of a client-side decrypt operation. */
export type DecryptResult = {
  text: string;
  html: string | null;
  /** Files in the message (attachments, a forwarded message), decrypted. */
  attachments: import("@/lib/pgp/mime").DecryptedAttachment[];
  verified: 'valid' | 'invalid' | 'unsigned' | 'no_key';
};

/** Result of a client-side sign operation. */
export type SignResult = {
  signature: string;
  micalg: string;
};
