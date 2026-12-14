/** A user as GET /api/admin/users lists them (times are Unix seconds). */
export interface AdminUser {
  login: string;
  isAdmin: boolean;
  disabled: boolean;
  disabledAt: number | null;
  createdAt: number | null;
  createdBy: string | null;
  lastLoginAt: number | null;
  mustChangePassword: boolean;
  /** Bytes of Rave's own data for the user; null when they have none yet. */
  dataBytes: number | null;
  /** Two-step verification (authenticator app, or a passkey for two-step or
   *  passwordless sign-in) enrolled; null when it could not be read. */
  twoStep: boolean | null;
  /** Bytes of their Files (versions and the trash too; part of dataBytes); null when Files are off. */
  filesBytes?: number | null;
  /** Their own Files quota in MB (0: none); null: the server's (`filesQuotaMb`). */
  filesQuotaMb?: number | null;
  /** Deleted at this time: sign-in off, mail kept until `purgeAt`. */
  deletionPendingAt?: number | null;
  purgeAt?: number | null;
}

/** GET /api/admin/users. */
export interface AdminUsers {
  users: AdminUser[];
  /** The server reaches the mailboxes (doveadm API): export and delete are offered. */
  mailAccess?: boolean;
  /** Days a deleted user's mail is kept (USER_DELETE_GRACE_DAYS). */
  deleteGraceDays?: number;
  /** Files are on (FILES_ENABLED). */
  filesEnabled?: boolean;
  /** The Files quota of users without their own, MB (0: none). */
  filesQuotaMb?: number;
}

/** POST /api/admin/users/{login}/export: a one-time link to the download. */
export interface ExportTicket {
  token: string;
  fileName: string;
}

/** One entry of GET /api/admin/log. */
export interface AdminLogEntry {
  id: number;
  at: number;
  admin: string;
  action: string;
  target: string | null;
  detail: string | null;
}

/** A one-time password, returned once by add and reset. */
export interface OneTimePassword {
  login: string;
  password: string;
}
