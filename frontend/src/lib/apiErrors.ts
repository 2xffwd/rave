/**
 * Server errors in the language shown.
 *
 * The backend's error body is `{ error: { code, message, status, detail? } }`
 * (backend/src/error.rs). `code` is stable and machine-readable; `message` is
 * English. Codes listed here are shown as `errors.server.<key>`, with `detail`
 * (a server's reply, a file name) filled in where the text has `{detail}`;
 * any other code shows the server's English message.
 */
import { translate } from "@/lib/i18n";

/** Error code (backend `error::codes` and the older ad-hoc ones) → key in `errors.server`. */
export const SERVER_ERROR_KEYS = {
  INVALID_CREDENTIALS: "invalidCredentials",
  CREDENTIALS_REQUIRED: "credentialsRequired",
  DUPLICATE_ACCOUNT: "duplicateAccount",
  SERVER_UNREACHABLE: "serverUnreachable",
  SERVER_CONNECTION_REFUSED: "serverConnectionRefused",
  SERVER_TIMEOUT: "serverTimeout",
  SERVER_TLS_FAILED: "serverTlsFailed",
  SERVER_BAD_RESPONSE: "serverBadResponse",
  SERVER_PROTOCOL: "serverProtocol",
  SMTP_AUTH_FAILED: "smtpAuthFailed",
  SEND_REJECTED: "sendRejected",
  SEND_FAILED: "sendFailed",
  NO_RECIPIENTS: "noRecipients",
  INVALID_RECIPIENT: "invalidRecipient",
  EMPTY_MESSAGE: "emptyMessage",
  ATTACHMENT_TOO_LARGE: "attachmentTooLarge",
  QUOTA_EXCEEDED: "quotaExceeded",
  DRAFT_SAVE_FAILED: "draftSaveFailed",
  FOLDER_NAME_EMPTY: "folderNameEmpty",
  FOLDER_NAME_TOO_LONG: "folderNameTooLong",
  FOLDER_NAME_INVALID: "folderNameInvalid",
  FOLDER_SYSTEM: "folderSystem",
  FOLDER_EXISTS: "folderExists",
  FOLDER_CREATE_FAILED: "folderCreateFailed",
  FOLDER_RENAME_FAILED: "folderRenameFailed",
  FOLDER_DELETE_FAILED: "folderDeleteFailed",
  SIEVE_UNAVAILABLE: "sieveUnavailable",
  SIEVE_REJECTED: "sieveRejected",
  SIEVE_NOT_CONFIGURED: "sieveNotConfigured",
  FILTER_INVALID: "filterInvalid",
  FILTER_CHANGED: "filterChanged",
  NAME_REQUIRED: "nameRequired",
  NAME_TOO_LONG: "nameTooLong",
  EMAIL_REQUIRED: "emailRequired",
  IDENTITY_EMAIL_EXISTS: "identityEmailExists",
  SUBJECT_TOO_LONG: "subjectTooLong",
  TEMPLATE_TOO_LARGE: "templateTooLarge",
  INVALID_SETTING: "invalidSetting",
  CONTACTS_IMPORT_INVALID: "contactsImportInvalid",
  INVALID_CODE: "invalidCode",
  PASSKEY_CREDENTIAL_STALE: "passkeyStale",
  ALREADY_ENROLLED: "passkeyAlreadyAdded",
  PRF_NOT_SUPPORTED: "passkeyPrfUnsupported",
  PASSKEY_ONLY: "passkeyOnly",
  INVALID_CURRENT_PASSWORD: "invalidCurrentPassword",
  PASSWORD_REJECTED: "passwordRejected",
  PASSWORD_CHANGE_FAILED: "passwordChangeFailed",
  FETCH_DISABLED: "fetchDisabled",
  FETCH_AUTH_FAILED: "fetchAuthFailed",
  FETCH_PORT_NOT_ALLOWED: "fetchPortNotAllowed",
  FETCH_HOST_NOT_ALLOWED: "fetchHostNotAllowed",
  FETCH_PLAIN_NOT_ALLOWED: "fetchPlainNotAllowed",
  FETCH_STARTTLS_FAILED: "fetchStarttlsFailed",
  FETCH_PROTOCOL: "fetchProtocol",
  FETCH_FOLDER_MISSING: "fetchFolderMissing",
  FETCH_DELIVERY_FAILED: "fetchDeliveryFailed",
  FETCH_NEEDS_LOGIN: "fetchNeedsLogin",
  FETCH_INVALID: "fetchInvalid",
  FETCH_RECIPIENT_REFUSED: "fetchRecipientRefused",
  FETCH_TOO_MANY_ACCOUNTS: "fetchTooManyAccounts",
  FETCH_PASSWORD_REQUIRED: "fetchPasswordRequired",
  FETCH_IMPORT_NOT_GMAIL: "fetchImportNotGmail",
  FETCH_IMPORT_NO_ALL_MAIL: "fetchImportNoAllMail",
  FETCH_IMPORT_BUSY: "fetchImportBusy",
  FETCH_SOURCE_CLEANUP_BUSY: "fetchSourceCleanupBusy",
  FETCH_SOURCE_CLEANUP_NOTHING: "fetchSourceCleanupNothing",
  FETCH_SOURCE_CLEANUP_CHANGED: "fetchSourceCleanupChanged",
  FETCH_NO_TRASH: "fetchNoTrash",
  FETCH_TRASH_MISSING: "fetchTrashMissing",
  FETCH_TRASH_NOT_PICKABLE: "fetchTrashNotPickable",
  FETCH_MOVE_UNSUPPORTED: "fetchMoveUnsupported",
  FETCH_OWN_MAILBOX: "fetchOwnMailbox",
  IDENTITY_SMTP_DISABLED: "identitySmtpDisabled",
  IDENTITY_SMTP_INVALID: "identitySmtpInvalid",
  IDENTITY_SMTP_ACCOUNT_MISSING: "identitySmtpAccountMissing",
  IDENTITY_SMTP_PORT_NOT_ALLOWED: "identitySmtpPortNotAllowed",
  IDENTITY_SMTP_HOST_NOT_ALLOWED: "identitySmtpHostNotAllowed",
  IDENTITY_SMTP_HOST_MISMATCH: "identitySmtpHostMismatch",
  IDENTITY_SMTP_PASSWORD_REQUIRED: "identitySmtpPasswordRequired",
  ACCOUNT_DISABLED: "accountDisabled",
  PASSWORD_CHANGE_REQUIRED: "passwordChangeRequired",
  NOT_ADMIN: "notAdmin",
  ADMIN_DISABLED: "adminDisabled",
  REAUTH_REQUIRED: "reauthRequired",
  ADMIN_2FA_REQUIRED: "admin2faRequired",
  ACCOUNT_NEEDS_ADMIN: "accountNeedsAdmin",
  LOGIN_NOT_ADDRESS: "loginNotAddress",
  TOTP_ALREADY_ENROLLED: "totpAlreadyEnrolled",
  TOTP_REQUIRED: "totpRequired",
  PASSKEY_REQUIRED: "passkeyRequired",
  ADMIN_PROTECTED: "adminProtected",
  USER_EXISTS: "userExists",
  USER_NOT_FOUND: "userNotFound",
  INVALID_LOGIN: "invalidLogin",
  USER_DIRECTORY_FAILED: "userDirectoryFailed",
  RATE_LIMITED: "rateLimited",
  MAIL_ACCESS_UNAVAILABLE: "mailAccessUnavailable",
  MAIL_ACCESS_FAILED: "mailAccessFailed",
  EXPORT_EXPIRED: "exportExpired",
  CONFIRMATION_MISMATCH: "confirmationMismatch",
  DELETION_PENDING: "deletionPending",
  NOT_PENDING: "notPending",
  TOKEN_LIMIT: "tokenLimit",
  OAUTH_DISABLED: "oauthDisabled",
  WEBHOOKS_DISABLED: "webhooksDisabled",
  WEBHOOK_LIMIT: "webhookLimit",
  WEBHOOK_URL_REFUSED: "webhookUrlRefused",
  IMMICH_NOT_CONNECTED: "immichNotConnected",
  IMMICH_URL_REFUSED: "immichUrlRefused",
  IMMICH_BAD_KEY: "immichBadKey",
  IMMICH_PERMISSION: "immichPermission",
  IMMICH_UNREACHABLE: "immichUnreachable",
  IMMICH_NOT_IMMICH: "immichNotImmich",
  IMMICH_NOT_FOUND: "immichNotFound",
  TAG_EXISTS: "tagExists",
  TAG_JOB_BUSY: "tagJobBusy",
  BULK_JOB_BUSY: "bulkJobBusy",
  DELETE_NOT_CONFIRMED: "deleteNotConfirmed",
  BULK_SET_CHANGED: "bulkSetChanged",
  AUTO_EMPTY_CHANGED: "autoEmptyChanged",
  AUTO_EMPTY_NOT_PREVIEWED: "autoEmptyNotPreviewed",
  BULK_FOLDER_RENUMBERED: "bulkFolderRenumbered",
  FOLDER_NOT_ARCHIVABLE: "folderNotArchivable",
  ARCHIVE_FOLDER_MISSING: "archiveFolderMissing",
  CALENDAR_RECURRENCE_INVALID: "calendarRecurrenceInvalid",
  CALENDAR_NOT_ORGANIZER: "calendarNotOrganizer",
  CALENDAR_CONFLICT: "calendarConflict",
  CALENDAR_SERVER_FAILED: "calendarServerFailed",
  CONTACT_CONFLICT: "contactConflict",
  CONTACT_EMPTY: "contactEmpty",
  CONTACT_ADDRESS_TAKEN: "contactAddressTaken",
  CONTACT_MERGE_STALE: "contactMergeStale",
  CONTACT_MERGE_NOT_OWN: "contactMergeNotOwn",
  CONTACT_MERGE_CONFLICT: "contactMergeConflict",
  CONTACT_MERGE_GONE: "contactMergeGone",
  CONTACT_MERGE_CHANGED: "contactMergeChanged",
  CONTACT_MERGE_LATER: "contactMergeLater",
  CONTACT_UNDO_LATER: "contactUndoLater",
  CONTACT_LINK_NOT_LINKABLE: "contactLinkNotLinkable",
  CHAT_LINK_LINKED: "chatLinkLinked",
  CHAT_LINK_CHANGED: "chatLinkChanged",
  FILES_DISABLED: "filesDisabled",
  FILES_NOT_FOUND: "filesNotFound",
  FILES_BAD_NAME: "filesBadName",
  FILES_NAME_TAKEN: "filesNameTaken",
  FILES_NOT_A_FOLDER: "filesNotAFolder",
  FILES_MOVE_INTO_ITSELF: "filesMoveIntoItself",
  FILES_IN_TRASH: "filesInTrash",
  FILES_NOT_IN_TRASH: "filesNotInTrash",
  FILES_QUOTA_EXCEEDED: "filesQuotaExceeded",
  FILES_TOO_LARGE: "filesTooLarge",
  FILES_IF_MATCH_REQUIRED: "filesIfMatchRequired",
  FILES_CONFLICT: "filesConflict",
  FILES_UPLOAD_FAILED: "filesUploadFailed",
  FILES_TOO_MANY_UPLOADS: "filesTooManyUploads",
  FILES_IMAGE_UNSUPPORTED: "filesImageUnsupported",
  FILES_IMAGE_TOO_LARGE: "filesImageTooLarge",
  FILES_IMAGE_BAD_OPS: "filesImageBadOps",
  FILES_IMAGE_FAILED: "filesImageFailed",
  FILES_IMAGE_UNAVAILABLE: "filesImageUnavailable",
  FILES_IMPORT_BUSY: "filesImportBusy",
  FILES_IMPORT_NO_GOOGLE: "filesImportNoGoogle",
  FILES_LINKS_DISABLED: "filesLinksDisabled",
  FILES_SHARING_DISABLED: "filesSharingDisabled",
  FILES_SHARING_CUSTOM_SERVER: "filesSharingCustomServer",
  FILES_LINK_LIMIT: "filesLinkLimit",
  FILES_SHARE_LIMIT: "filesShareLimit",
  FILES_LINK_BAD_EXPIRY: "filesLinkBadExpiry",
  FILES_LINK_BAD_PASSWORD: "filesLinkBadPassword",
  FILES_LINK_BAD_LIMIT: "filesLinkBadLimit",
  FILES_SHARE_USER_NOT_FOUND: "filesShareUserNotFound",
  FILES_SHARE_LOOKUP_LIMIT: "filesShareLookupLimit",
  FILES_SHARE_SELF: "filesShareSelf",
  FILES_SHARE_NOT_FOUND: "filesShareNotFound",
  NOTEBOOK_DISABLED: "notebookDisabled",
  NOTEBOOK_NOT_FOUND: "notebookNotFound",
  NOTEBOOK_CYCLE: "notebookCycle",
  NOTEBOOK_ALREADY_THERE: "notebookAlreadyThere",
  NOTEBOOK_IN_TRASH: "notebookInTrash",
  NOTEBOOK_NOT_IN_TRASH: "notebookNotInTrash",
  NOTEBOOK_CONFLICT: "notebookConflict",
  NOTEBOOK_TOO_LARGE: "notebookTooLarge",
  NOTEBOOK_IMPORT_BUSY: "notebookImportBusy",
  LINK_NOT_FOUND: "linkNotFound",
  LINK_WRONG_PASSWORD: "linkWrongPassword",
  LINK_LOCKED: "linkLocked",
  LINK_BUSY: "linkBusy",
  LINK_PASSWORD_REQUIRED: "linkPasswordRequired",
} as const;

type ServerErrorCode = keyof typeof SERVER_ERROR_KEYS;

/** The `error` object of a server error body. */
export interface ApiErrorBody {
  code?: string;
  message?: string;
  status?: number;
  detail?: string;
  accountId?: string;
}

function isKnownCode(code: string | undefined): code is ServerErrorCode {
  return code !== undefined && Object.prototype.hasOwnProperty.call(SERVER_ERROR_KEYS, code);
}

/** The text to show for a server error: translated by code, else the server's message. */
export function localizeApiError(error: ApiErrorBody): string {
  // The public demo (DEMO_MODE) refusing something, or one of its limits.
  if (error.code === "DEMO_MODE") return translate("demo")("refused");
  if (error.code === "DEMO_LIMIT") return translate("demo")("limit");
  if (isKnownCode(error.code)) {
    return translate("errors.server")(SERVER_ERROR_KEYS[error.code], { detail: error.detail ?? "" });
  }
  return error.message || translate("errors")("unexpected");
}

/**
 * A failed API request. `message` is the text to show (translated when the
 * code is known); `code`, `status` and `detail` are the server's.
 */
export class ApiRequestError extends Error {
  readonly code?: string;
  readonly status?: number;
  readonly detail?: string;
  /** The server's own (English) message. */
  readonly serverMessage?: string;

  constructor(error: ApiErrorBody, status?: number) {
    super(localizeApiError(error));
    this.name = "ApiRequestError";
    this.code = error.code;
    this.status = error.status ?? status;
    this.detail = error.detail;
    this.serverMessage = error.message;
  }
}

/**
 * The text to show for anything a request threw: a server error's (translated)
 * message, "Could not reach the server" when the request never got an answer,
 * else a generic error.
 */
export function errorMessage(err: unknown): string {
  if (err instanceof ApiRequestError) return err.message;
  // fetch() rejects with a TypeError when the network or the server is down.
  if (err instanceof TypeError) return translate("errors")("network");
  if (err instanceof Error && err.message) return err.message;
  return translate("errors")("unexpected");
}
