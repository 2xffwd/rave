/** Files (issue #79): the server's types (backend routes/files.rs), in one place. */
export type { FileEntry } from "./generated/FileEntry";
export type { FileCrumb } from "./generated/FileCrumb";
export type { FileListResponse } from "./generated/FileListResponse";
export type { FileItemsResponse } from "./generated/FileItemsResponse";
export type { FileDetailResponse } from "./generated/FileDetailResponse";
export type { FileUploadResponse } from "./generated/FileUploadResponse";
export type { FileConflictResponse } from "./generated/FileConflictResponse";
export type { FileVersionEntry } from "./generated/FileVersionEntry";
export type { FileVersionsResponse } from "./generated/FileVersionsResponse";
export type { FilesUsage } from "./generated/FilesUsage";
export type { FileSourceMessage } from "./generated/FileSourceMessage";
export type { MailAttachmentItem } from "./generated/MailAttachmentItem";
export type { MailAttachmentGroup } from "./generated/MailAttachmentGroup";
export type { MailAttachmentsResponse } from "./generated/MailAttachmentsResponse";
export type { FileSourceChat } from "./generated/FileSourceChat";
export type { ChatFileItem } from "./generated/ChatFileItem";
export type { ChatFileGroup } from "./generated/ChatFileGroup";
export type { ChatFilesResponse } from "./generated/ChatFilesResponse";
export type { FilesImportView } from "./generated/FilesImportView";
export type { FilesImportListResponse } from "./generated/FilesImportListResponse";
export type { FilesImportStartResponse } from "./generated/FilesImportStartResponse";
export type { ImportCounts } from "./generated/ImportCounts";
export type { ImportNotImported } from "./generated/ImportNotImported";
export type { ImmichAsset } from "./generated/ImmichAsset";
export type { ImmichAlbum } from "./generated/ImmichAlbum";
export type { ImmichAssetsResponse } from "./generated/ImmichAssetsResponse";
export type { ImmichAlbumsResponse } from "./generated/ImmichAlbumsResponse";
export type { ImmichAccountView } from "./generated/ImmichAccountView";
export type { ImmichAccountResponse } from "./generated/ImmichAccountResponse";
export type { ImmichProblem } from "./generated/ImmichProblem";

/** `file_type` of a file (a folder's is `folder`). */
export type FileKind = "docs" | "sheets" | "slides" | "pdf" | "images" | "other" | "folder";

/** The sort orders of `GET /api/files`. */
export type FileSort = "name" | "modified" | "size" | "type";

/** What to do with an upload whose name is taken (`?conflict=`). */
export type UploadConflict = "rename" | "version" | "fail";

/*
 * Sharing (#118, backend routes/files_share.rs): public links and read-only
 * shares with other users of the server.
 */

/** An item as the people it is shared with see it. */
export interface SharedEntry {
  id: number;
  name: string;
  kind: "file" | "folder";
  file_type: FileKind;
  size: number;
  mime: string;
  modified_at: number;
}

export interface SharedCrumb {
  id: number;
  name: string;
}

/** The server's sharing settings, as the Share dialog needs them. */
export interface SharingSettings {
  public_links: boolean;
  sharing: boolean;
  /** The longest expiry in days (0: no cap, and "never" is allowed). */
  max_days: number;
  default_days: number;
}

/** A public link as its owner sees it. */
export interface LinkEntry {
  id: string;
  file_id: number;
  token: string;
  created_at: number;
  expires_at: number | null;
  has_password: boolean;
  max_downloads: number | null;
  downloads: number;
  last_access_at: number | null;
  /** Expired or at its download limit. */
  expired: boolean;
  /** In Shared by me: the item (absent when gone or in the trash). */
  item?: SharedEntry;
}

/** A share with a user as its owner sees it. */
export interface ShareEntry {
  id: string;
  file_id: number;
  login: string;
  created_at: number;
  last_access_at: number | null;
  item?: SharedEntry;
}

export interface ItemSharingResponse {
  settings: SharingSettings;
  links: LinkEntry[];
  shares: ShareEntry[];
}

export type SharedByMeResponse = ItemSharingResponse;

/** A share as its recipient sees it. */
export interface SharedWithMeEntry {
  id: string;
  owner: string;
  created_at: number;
  item: SharedEntry;
}

export interface SharedWithMeResponse {
  items: SharedWithMeEntry[];
}

export interface SharedFolderResponse {
  owner: string;
  item: SharedEntry;
  path: SharedCrumb[];
  items: SharedEntry[];
  total: number;
}

/** What the public page gets (`GET /api/public/files/{token}`). */
export interface PublicLinkResponse {
  password_required: boolean;
  locked?: boolean;
  item?: SharedEntry;
  expires_at?: number | null;
  owner?: string;
  /** A download limit is set: no previews. */
  limited?: boolean;
  path?: SharedCrumb[];
  items?: SharedEntry[];
  total?: number;
}

export interface CreateLinkOptions {
  /** Days until it expires; null: never. */
  expires_days: number | null;
  password?: string;
  max_downloads?: number | null;
}
