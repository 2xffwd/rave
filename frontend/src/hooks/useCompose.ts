"use client";

import { cleanRecipient } from "@/lib/recipients";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { PgpSendRequest } from "@/types/pgp";
import type { FolderId } from "@/types/folder";
import type { SendRequest } from "@/types/generated/SendRequest";
import type { SendResponse } from "@/types/generated/SendResponse";
import type { EnqueueResponse } from "@/types/generated/EnqueueResponse";
import type { ListResponse } from "@/types/generated/ListResponse";
import type { StatusResponse } from "@/types/generated/StatusResponse";
import type { PgpBodyResponse } from "@/types/generated/PgpBodyResponse";
import { apiPost, apiGet, apiDelete } from "@/lib/api";
import { uploadDraftFiles } from "@/lib/draftUpload";

export type { OutboxEntry } from "@/types/generated/OutboxEntry";

export type SendParams = {
  to: string;
  cc: string;
  bcc: string;
  subject: string;
  body: string;
  htmlBody: string | null;
  inReplyTo: string | null;
  references: string | null;
  /** UUID of the draft this send originates from, if any. Used to clean up the IMAP copy after send. */
  draftId: string | null;
  fromIdentityId: number | null;
  pgp?: PgpSendRequest | null;
  /** "Send later": when to send (sent to the server as a UTC instant). */
  sendAt?: Date | null;
  /** "Remind me if no reply in N days": the message comes back to the inbox then without a reply. */
  followUpDays?: number | null;
};

/**
 * OpenPGP: the body this message would be sent with (text, HTML, inline
 * images, attachments), 7-bit, for the browser to sign or encrypt as it is.
 */
export function fetchPgpBody(params: SendParams): Promise<PgpBodyResponse> {
  return apiPost<PgpBodyResponse>("/messages/pgp-body", toSendRequest({ ...params, pgp: null }));
}

function toSendRequest(params: SendParams): SendRequest {
  return {
    to: parseRecipients(params.to),
    cc: parseRecipients(params.cc),
    bcc: parseRecipients(params.bcc),
    subject: params.subject,
    text_body: params.body,
    html_body: params.htmlBody,
    in_reply_to: params.inReplyTo,
    references: params.references,
    draft_id: params.draftId,
    from_identity_id: params.fromIdentityId,
    pgp: params.pgp ?? null,
    send_at: params.sendAt ? params.sendAt.toISOString() : null,
    follow_up_days: params.followUpDays ?? null,
  };
}

type UploadResponse = {
  attachments: {
    id: string;
    filename: string;
    content_type: string;
    size: number;
  }[];
};

type DeleteAttachmentResponse = {
  status: string;
};

/** Parameters for saving a draft. `uuid` is client-generated and stable across saves. */
type SaveDraftParams = {
  /** Client-generated UUID. Used as the path segment and embedded as Message-ID in IMAP. */
  uuid: string;
  to: string;
  cc: string;
  bcc: string;
  subject: string;
  textBody: string;
  htmlBody: string | null;
  inReplyTo: string | null;
  references: string | null;
  /** The identity the draft is from (written as its From); absent: the login. */
  fromIdentityId?: number | null;
};

type SaveDraftResponse = {
  status: string;
  /** UID of the saved copy in the Drafts folder. */
  uid?: number;
};

/** One staged attachment for a draft, as returned by the backend. */
export type DraftAttachment = {
  id: string;
  filename: string;
  content_type: string;
  size: number;
  created_at: string;
};

export type DraftAttachmentsResponse = {
  attachments: DraftAttachment[];
};

function parseRecipients(raw: string): string[] {
  return raw
    .split(",")
    .map(cleanRecipient)
    .filter((s) => s.length > 0);
}

/** Immediate send, bypassing the outbox/undo-delay queue. Not used by the
 * compose flow (which goes through `useEnqueueOutbox` instead so sends are
 * undoable and retryable) - kept for callers that want a direct send. */
export function useSendMessage() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (params: SendParams) =>
      apiPost<SendResponse>("/messages/send", toSendRequest(params)),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ["messages"] });
      queryClient.invalidateQueries({ queryKey: ["folders"] });
    },
  });
}

/** Queue a message for sending after the user's undo-send delay. Returns
 * immediately with the outbox entry id, used to undo via `useCancelOutbox`. */
export function useEnqueueOutbox() {
  return useMutation({
    mutationFn: (params: SendParams) =>
      apiPost<EnqueueResponse>("/outbox", toSendRequest(params)),
  });
}

/** List entries still scheduled or permanently failed. */
export function useOutboxList() {
  return useQuery({
    queryKey: ["outbox"],
    queryFn: () => apiGet<ListResponse>("/outbox"),
  });
}

/** Undo (while scheduled) or discard (while failed) a queued send. */
export function useCancelOutbox() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => apiDelete<StatusResponse>(`/outbox/${id}`),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ["outbox"] });
    },
  });
}

/** Requeue a permanently failed entry for an immediate retry. */
export function useRetryOutbox() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => apiPost<StatusResponse>(`/outbox/${id}/retry`, {}),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ["outbox"] });
    },
  });
}

/** Send a scheduled ("Send later") message right away. */
export function useSendNowOutbox() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => apiPost<StatusResponse>(`/outbox/${id}/send-now`, {}),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ["outbox"] });
    },
  });
}

export function useUploadAttachment() {
  const queryClient = useQueryClient();
  return useMutation({
    // One request a file (lib/draftUpload); each is shown as it arrives.
    mutationFn: async ({
      draftId,
      files,
      onUploaded,
    }: {
      draftId: string;
      files: File[];
      onUploaded?: (attachments: UploadResponse["attachments"]) => void;
    }): Promise<UploadResponse> => ({ attachments: await uploadDraftFiles(draftId, files, { onUploaded }) }),
    // Reopening the draft must fetch its attachment list again, not reuse an old one.
    onSuccess: (_, { draftId }) => queryClient.removeQueries({ queryKey: ["draft-attachments", draftId] }),
  });
}

export function useDeleteAttachment() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      draftId,
      attachmentId,
    }: {
      draftId: string;
      attachmentId: string;
    }) =>
      apiDelete<DeleteAttachmentResponse>(
        `/drafts/${draftId}/attachments/${attachmentId}`,
      ),
    onSuccess: (_, { draftId }) => queryClient.removeQueries({ queryKey: ["draft-attachments", draftId] }),
  });
}

/** Save draft body to IMAP via POST /drafts/{uuid}. The UUID travels in the path, not the body. */
export function useSaveDraft() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (params: SaveDraftParams) =>
      apiPost<SaveDraftResponse>(`/drafts/${params.uuid}`, {
        to: params.to,
        cc: params.cc,
        bcc: params.bcc,
        subject: params.subject,
        text_body: params.textBody,
        html_body: params.htmlBody,
        in_reply_to: params.inReplyTo,
        references: params.references,
        from_identity_id: params.fromIdentityId ?? null,
      }),
    // The saved draft replaces the old one on the server under a new UID;
    // refresh the lists so Drafts shows (and opens) the new copy.
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ["messages"] });
      queryClient.invalidateQueries({ queryKey: ["folders"] });
    },
  });
}

/** Delete/discard a draft: expunges from IMAP and removes staging record. */
export function useDeleteDraft() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (uuid: string) =>
      apiDelete<{ status: string }>(`/drafts/${uuid}`),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ["messages"] });
      queryClient.invalidateQueries({ queryKey: ["folders"] });
    },
  });
}

/** Returned by GET /drafts/reply-for/:message_id when a reply draft exists. */
export type ReplyDraftRef = {
  uuid: string;
  imap_uid: number | null;
  /** Opaque, single-use token - see `FolderId`. Use directly, right away. */
  draft_folder_id: FolderId;
};

/**
 * Eagerly fetch the reply draft for a message as soon as it is opened.
 * Result is cached by React Query so Reply clicks read it synchronously.
 * Returns null when no draft exists (404) or messageId is empty.
 */
export function useReplyDraft(messageId: string | null) {
  return useQuery({
    queryKey: ["reply-draft", messageId],
    queryFn: () =>
      apiPost<ReplyDraftRef>(`/drafts/reply-for`, { message_id: messageId! }).catch(
        () => null,
      ),
    enabled: !!messageId,
    staleTime: 30_000,
  });
}

/** Fetch staged attachments for a draft UUID (used when reopening a draft from IMAP). */
export function useGetDraftAttachments(uuid: string | null) {
  return useQuery({
    queryKey: ["draft-attachments", uuid],
    queryFn: () =>
      apiGet<DraftAttachmentsResponse>(`/drafts/${uuid}/attachments`),
    enabled: !!uuid,
  });
}
