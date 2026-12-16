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
