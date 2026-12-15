/** Chat (Matrix and the networks bridged into it): what /api/chat/* returns. */

export interface ChatState {
  /** null: chat is not set up on this server. */
  mode: "internal" | "external" | null;
  server_name: string | null;
  connected: boolean;
  user_id: string | null;
  bridges_available: boolean;
  /** The user may connect their own Matrix account (older servers leave it out). */
  external_available?: boolean;
  /** The user's own Matrix account on another homeserver, next to the internal one. */
  external?: ChatExternalAccount | null;
  /**
   * The server's own chat was turned off by its administrator while the user
   * had it on (also with `mode: null`); their chats are kept for when it is on
   * again. Older servers leave it out.
   */
  server_chat_off?: boolean;
}

export interface ChatExternalAccount {
  user_id: string | null;
  device_id: string | null;
  homeserver: string;
  server_name: string | null;
  auth: "password" | "oauth" | null;
  /** The homeserver no longer accepts Rave's sign-in: connect again. */
  token_rejected: boolean;
}

/** What a homeserver offers (POST /chat/connect/discover). */
export interface ChatDiscovery {
  homeserver: string;
  server_name: string | null;
  oauth: { issuer: string; device_code: boolean; registration: boolean } | null;
  password: boolean;
  sliding_sync: boolean;
  /** Browser sign-in can come back to this Rave (it is on https). */
  oauth_redirect: boolean;
}

export type ChatDeviceLogin =
  | {
      status: "pending";
      user_code: string;
      verification_uri: string;
      verification_uri_complete: string | null;
      expires_at: number;
    }
  | { status: "connected"; user_id: string }
  | { status: "denied" }
  | { status: "expired" }
  | { status: "failed"; error: string };

export type ChatAccount = "main" | "external";

export interface ChatCryptoState {
  /** "Enabled", "Disabled", "Incomplete" or "Unknown". */
  recovery: string;
  cross_signing: { has_master: boolean; has_self_signing: boolean; has_user_signing: boolean } | null;
  device_verified: boolean | null;
  device_cross_signed_by_owner: boolean | null;
  backup_state: string;
  backup_on_server: boolean | null;
  /** The account has cross-signing at all. */
  identity: boolean;
  device_id: string | null;
}

export interface ChatVerification {
  phase: "none" | "incoming" | "waiting" | "emoji" | "confirmed" | "done" | "cancelled";
  incoming?: boolean;
  emoji?: { symbol: string; description: string }[] | null;
  other_device?: { device_id: string; name: string | null } | null;
  cancel_reason?: string | null;
  cancelled_by_us?: boolean | null;
}

export interface ChatInvite {
  id: string;
  name: string | null;
  inviter: string | null;
  inviter_name: string | null;
  direct: boolean;
  account: ChatAccount;
  homeserver: string | null;
  network: string | null;
}

/**
 * What a message shows as (the server decides): "message" (`body` the
 * text), "media" (`msgtype` m.image/m.file/m.video/m.audio, `filename`, `body`
 * the caption or null), "sticker", "poll" (`body` the question), "call",
 * "system" (a bridge's notice: `system` the icon, `body` its text), "waiting"
 * (WhatsApp has yet to send it), "unsupported", "view_once", "redacted",
 * "utd" / "utd:<reason>" (could not be decrypted: the only kind that means
 * so), "other". Older servers leave it out.
 */
export interface ChatShown {
  kind?: string | null;
  body: string | null;
  msgtype?: string | null;
  filename?: string | null;
  /** A "call": "voice" or "video" when the bridge says (a call on the network). */
  call_type?: string | null;
  /** A "call" that was missed (or rejected). */
  call_missed?: boolean;
  /** A "system" line's icon. */
  system?: ChatSystemIcon | null;
  /** A "poll": its question and options (null: only the question is known). */
  poll?: ChatPoll | null;
  /** A "media" file that is a contact card (vCard). */
  contact?: boolean;
  /** Forwarded (the bridge's "Forwarded" line is taken off the text). */
  forwarded?: boolean;
  /** Sent in a chat with disappearing messages. */
  disappearing?: boolean;
}

export type ChatSystemIcon = "timer" | "history" | "calendar" | "pin" | "payment" | "security" | "info";

/** A poll as the bridge sent it (`org.matrix.msc3381.poll.start`); votes are cast in the app. */
export interface ChatPoll {
  question: string | null;
  options: { id: string; text: string }[];
  max_selections: number;
  disclosed: boolean;
}

/** A room's newest message with something to show. */
export interface ChatLast extends ChatShown {
  sender: string;
  sender_name: string | null;
  /** Matrix HTML (formatted_body) or null; shown sanitized (lib/sanitize). */
  formatted?: string | null;
  own: boolean;
}

/** How a room notifies. */
export type ChatNotifyLevel = "all" | "mentions" | "off";

export interface ChatRoom {
  history_id?: number;
  id: string;
  name: string | null;
  /** "whatsapp", "signal", ...; null for a plain Matrix room. */
  network: string | null;
  is_group: boolean;
  direct: boolean;
  /** The one other person of a chat with one (their Matrix ID); null in groups (older servers leave it out). */
  partner?: string | null;
  unread: number;
  notifications: number;
  /** Muted in Matrix (push rules), or snoozed: left out of the Chat icon's count (older servers leave it out). */
  muted?: boolean;
  /**
   * The room's notification level (Matrix push rules, shared with other clients): every message,
   * mentions and replies only, or none (also while snoozed). Older servers leave it out.
   */
  notify?: ChatNotifyLevel;
  /** The level is the user's own choice for this room (not the account's default). */
  notify_custom?: boolean;
  /** While muted (`notify` off): when it was muted in Rave (ms), so the list keeps it there; null when not known. */
  muted_since?: number | null;
  /** Muted for a while: when it goes back (ms), else null. */
  snoozed_until?: number | null;
  /** The user's network logins the room is in (`whatsapp:46700000000`), as far as the bridge says. */
  logins?: string[];
  /** Tagged low priority: left out of the Chat icon's count. */
  low_priority?: boolean;
  /** When the last message was sent, ms; null when the room has none. */
  ts: number | null;
  last: ChatLast | null;
  /** The room's picture, else in a chat with one person theirs: a path under /api (see ChatAvatar), or null. */
  avatar: string | null;
  /** The bridge's `com.beeper.room_features` (what the network takes), or null. */
  features?: RoomFeatures | null;
  /** Which of the user's accounts the room is in (older servers leave it out). */
  account?: ChatAccount;
  /** The external account's server name, else null. */
  homeserver?: string | null;
  /** Marked unread by the user (cleared when the room is read). */
  marked_unread?: boolean;
  /** A bridge's management room (its bot's notices and commands): the bridge's id, else null. Not a chat. */
  bridge_room?: string | null;
}

/** Per message type (`m.image`, `m.file`, ...): which file types and how large. */
export interface RoomFileFeatures {
  /** Type (or `image/*`, `*\/*`) → support level: -2 rejected, -1 dropped, 0 unsupported, 1 partly, 2 fully. */
  mime_types?: Record<string, number>;
  /** Bytes. */
  max_size?: number;
  caption?: number;
}

/** What a bridged network supports in a room (mautrix bridgev2), as far as Rave reads it. */
export interface RoomFeatures {
  file?: Record<string, RoomFileFeatures>;
  /** Formatting kind (`bold`, `inline_code`, `user_link`, ...) → support level. */
  formatting?: Record<string, number>;
  reply?: number;
  thread?: number;
  reaction?: number;
  /** Reactions one person may have on a message (WhatsApp: 1; the oldest makes way). */
  reaction_count?: number;
  /** The only reactions the network takes. */
  allowed_reactions?: string[];
  /** Custom emoji (mxc://) as reactions (Slack). */
  custom_emoji_reactions?: boolean;
  edit?: number;
  edit_max_count?: number;
  /** Seconds. */
  edit_max_age?: number;
  delete?: number;
  delete_max_age?: number;
  delete_for_me?: boolean;
  [key: string]: unknown;
}

/** A media message's file (the server never sends the key of an encrypted one). */
export interface ChatMedia {
  /** m.image, m.video, m.audio, m.file or m.sticker. */
  msgtype: string;
  mimetype: string | null;
  size: number | null;
  width: number | null;
  height: number | null;
  /** Milliseconds. */
  duration: number | null;
  mxc: string;
  encrypted: boolean;
  /** A thumbnail can be had (`?thumbnail=1`), with its size if known; null: none. */
  thumbnail: { mimetype: string | null; width: number | null; height: number | null } | null;
}

export interface ChatRoomsResponse {
  rooms: ChatRoom[];
  /** How many invites (older servers: a count only). */
  invites: number | unknown[];
  invite_list?: ChatInvite[];
  /** The bridges' management rooms, kept out of `rooms` (older servers leave it out). */
  bridge_rooms?: ChatRoom[];
}

export interface ChatMessage extends ChatShown {
  delivery_status?: {
    state: "sending" | "sent" | "delivered" | "read" | "failed";
    delivered: number;
    read: number;
    total: number | null;
  } | null;
  event_id: string;
  sender: string;
  sender_name: string | null;
  /** The sender's picture (a path under /api, see ChatAvatar), or null; older servers leave it out. */
  sender_avatar?: string | null;
  /** A bot's or webhook's own profile for this message (Slack): `sender_name` and `sender_avatar` are its. */
  profile_id?: string | null;
  own: boolean;
  ts: number;
  /** Matrix HTML (formatted_body) or null; shown sanitized, else `body`. */
  formatted?: string | null;
  kind: string;
  msgtype: string | null;
  /** For media and stickers: the file (GET /chat/rooms/{room}/media/{event_id}). */
  media?: ChatMedia | null;
  /** The message this one answers (older servers leave it out). */
  in_reply_to?: ChatReplyTo | null;
  /** In a thread: the thread's first message. */
  thread_root?: string | null;
  /** On a thread's first message: how many answers the server counts. */
  thread_replies?: number | null;
  /** The bridge's previews of links in the message (older servers leave it out). */
  link_previews?: ChatLinkPreview[];
  /** The event (the message or its edit) whose previews these are: their pictures are asked for by it. */
  previews_event?: string | null;
  /** Reactions, one entry per key, in the order they came (older servers leave it out). */
  reactions?: ChatReaction[];
  /** The text was corrected (body and formatted are the latest). */
  edited?: boolean;
  /** The user may edit / delete it (their own); the room's features may still say no (lib/chatActions). */
  editable?: boolean;
  redactable?: boolean;
  /**
   * Someone else deleted it and the user keeps such messages (Settings → Chat):
   * the kept copy is shown, marked. `kind`: "deleted" (by its sender or a
   * moderator) or "disappeared" (a disappearing-message timer); `at` in ms.
   */
  deleted?: ChatDeleted | null;
}

export interface ChatDeleted {
  kind: "deleted" | "disappeared";
  at: number;
}

/** One reaction key on a message and who reacted with it. */
export interface ChatReaction {
  /** An emoji, a shortcode, or for a custom emoji (Slack) an mxc:// URI. */
  key: string;
  count: number;
  /** The user is among them (a click takes it back). */
  own: boolean;
  /** Up to 30 of them (`own`: the user). */
  senders: { user_id: string; name: string; own?: boolean }[];
  /** A custom emoji's picture (a path under /api, see ChatAvatar), else null. */
  image?: string | null;
  /** A custom emoji's `:name:`, when known. */
  shortcode?: string | null;
}

/** A saved message (GET /chat/saved), as it shows now; `kind` "missing" when it cannot be had. */
export interface ChatSavedMessage extends ChatShown {
  room: string;
  event_id: string;
  saved_at: number;
  room_name?: string | null;
  network?: string | null;
  sender?: string;
  sender_name?: string | null;
  own?: boolean;
  ts?: number | null;
  formatted?: string | null;
}

/** A link preview as the bridge sent it (`com.beeper.linkpreviews`); nothing is fetched from the link. */
export interface ChatLinkPreview {
  /** Its place among the message's previews: the picture is `?preview=<index>`. */
  index: number;
  url: string;
  title: string | null;
  description: string | null;
  site: string | null;
  image: { width: number | null; height: number | null; mimetype: string | null } | null;
}

/** The message a message answers, as far as it could be loaded (sender null: not loaded). */
export interface ChatReplyTo extends ChatShown {
  event_id: string;
  sender: string | null;
  sender_name: string | null;
  own?: boolean;
}

/** Someone in a room who can be mentioned (GET /chat/rooms/{room}/members). */
export interface ChatMember {
  user_id: string;
  name: string;
  /** Their picture (a path under /api), or null; older servers leave it out. */
  avatar?: string | null;
}

/** A person in a room as the profile panel shows them (GET /chat/rooms/{room}/members/{user}). */
export interface ChatProfile {
  user_id: string;
  name: string;
  /** Their picture (a path under /api, see ChatAvatar), or null. */
  avatar: string | null;
  own: boolean;
  /** A bridge's bot. */
  bot: boolean;
  membership: "join" | "invite" | "leave" | "ban" | "knock";
  /** The network they are on (`whatsapp`, ...), `matrix` for a Matrix user; null for a bot. */
  network: string | null;
  /** The bridge whose ghost (or bot) they are; `name` null when Rave does not run it. */
  bridge: { id: string; name: string | null } | null;
  /** Who they are on the network as the bridge says (`tel:+46…`, `mailto:…`, a user name); empty when not known. */
  identifiers: string[];
  /** Their Matrix ID's server. */
  server: string;
}

export interface ChatTimeline {
  messages: ChatMessage[];
  utd: number;
  prev_available: boolean;
  /**
   * The server answered from the room's cached page (the room is slow to load):
   * the fresh one follows as a ChatTimelineFresh event. Older servers leave it out.
   */
  stale?: boolean;
  /** When the cached page was rendered (ms), with `stale`; else null. */
  as_of?: number | null;
}

export interface BridgeLoginFlow {
  id: string;
  name: string;
  description: string;
}

export interface BridgeLogin {
  id: string;
  name: string;
  /** The bridge state: CONNECTED, CONNECTING, BACKFILLING, TRANSIENT_DISCONNECT, BAD_CREDENTIALS, LOGGED_OUT, UNKNOWN_ERROR, ... */
  state: string;
  /** The bridge's error code for the state (`wa-logged-out`), else null. */
  state_error?: string | null;
  /** What the bridge says of the state, as it says it (not translated), else null. */
  state_message?: string | null;
  /** When the state was set, seconds. */
  state_ts?: number | null;
  /** What `chat_muted_logins` holds to mute this login's chats (`whatsapp:46700000000`); older servers leave it out. */
  mute_key?: string;
}

export interface BridgeInputField {
  /** username, password, phone_number, email, 2fa_code, token, url, domain, select, captcha_code. */
  type: string;
  id: string;
  name: string;
  description?: string;
  pattern?: string;
  default_value?: string;
  optional?: boolean;
  /** For `select`: the choices. */
  options?: string[];
}

/** An image (a captcha, say) shown with a `user_input` step. */
export interface BridgeInputAttachment {
  type?: string;
  filename?: string;
  /** Base64. */
  content?: string;
  info?: { mimetype?: string; w?: number; h?: number };
}

/** Where a `cookies` step's field comes from in a signed-in browser. */
export interface BridgeCookieSource {
  type: "cookie" | "local_storage" | "request_header" | "request_body" | "special" | string;
  name: string;
  request_url_regex?: string;
  cookie_domain?: string;
}

export interface BridgeCookieField {
  id: string;
  required?: boolean;
  sources?: BridgeCookieSource[];
  pattern?: string;
}

export interface BridgeCookiesParams {
  /** Where to sign in. */
  url?: string;
  user_agent?: string;
  fields?: BridgeCookieField[];
  /** Script for an embedded browser (the Android app): evaluates to a promise of field id → value. */
  extract_js?: string;
}

/** A step of a mautrix bridgev2 login (provisioning API), as the bridge sent it. */
export type BridgeStep =
  | {
      type: "display_and_wait";
      step_id?: string;
      instructions?: string;
      display_and_wait: { type: "qr" | "code" | "emoji" | "nothing"; data?: string; image_url?: string };
    }
  | {
      type: "user_input";
      step_id?: string;
      instructions?: string;
      user_input: { fields: BridgeInputField[]; attachments?: BridgeInputAttachment[] | null };
    }
  | { type: "cookies"; step_id?: string; instructions?: string; cookies?: BridgeCookiesParams }
  | { type: "complete"; step_id?: string; instructions?: string }
  | { type: "error"; errcode?: string; error?: string };

export interface BridgeLoginFinished {
  result: "complete" | "error" | "cancelled";
  step: BridgeStep | null;
  at?: number;
}

/** A login in progress (its last step), or how it ended. */
export interface BridgeLoginStatus {
  login_id: string;
  step?: BridgeStep;
  finished?: BridgeLoginFinished;
}

export interface ChatBridge {
  id: string;
  name: string;
  network: string | null;
  login_flows: BridgeLoginFlow[] | null;
  logins: BridgeLogin[] | null;
  active_login: { login_id: string; step: BridgeStep } | null;
  /** The bridge could not be asked (not set up, down). */
  error?: string;
  /** The user's room with the bridge's bot (its notices and commands), else null. */
  management_room?: string | null;
}

export interface ChatBridgesResponse {
  user_id: string;
  bridges: ChatBridge[];
}

/** Chat events on the realtime WebSocket (`{type, data}` like the mail events). */
export type ChatWsEvent =
  | {
      type: "ChatMessage";
      data: {
        room: string;
        room_name: string | null;
        sender: string;
        sender_name?: string | null;
        own?: boolean;
        network?: string | null;
        body: string;
        formatted?: string | null;
        msgtype?: string | null;
        /** "message", "media", "edit" (changes an earlier message) or "other". */
        kind?: string;
        filename?: string | null;
        event_id: string;
        ts: number;
        /** In a bridge's management room: the bridge's id (its notices change a login's state, not the chat list). */
        bridge_room?: string;
      };
    }
  | { type: "ChatRoomUpdate"; data: { room: ChatRoom } }
  /** The user is no longer in the room (e.g. a bridge deleted its portal): it leaves the list. */
  | { type: "ChatRoomGone"; data: { room: string } }
  /** A reaction came or went, or a message was deleted: the room's timeline loads again. */
  | { type: "ChatTimelineChange"; data: { room: string; kind: "reaction" | "redaction" | string } }
  /**
   * The fresh page of a room a window was shown from the cache: for the timeline
   * asked with `back`, answered from the page rendered at `base` (its `as_of`).
   * A message unchanged since then is only its event ID.
   */
  | {
      type: "ChatTimelineFresh";
      data: { room: string; back: number; base: number; messages: (ChatMessage | string)[]; utd: number; prev_available: boolean };
    }
  | { type: "ChatBridgeLogin"; data: { bridge: string; login_id: string; step: BridgeStep } }
  /** Who is typing in a room now (not the user); empty when nobody is. */
  | { type: "ChatTyping"; data: { room: string; users: { user_id: string; name: string }[] } };

/** A message's event as JSON (GET /chat/rooms/{room}/events/{event}/source). */
export interface ChatEventSource {
  event: unknown;
  /** Its latest edit, or null. */
  edit: unknown;
  encrypted: boolean;
}

/** A person in chats linked to one of the user's contacts (GET /api/chat/links). */
export interface ChatLink {
  /** The person's Matrix ID. */
  user_id: string;
  contact_id: string;
  /** What chat shows for them: the contact's name, else its address or phone. */
  name: string;
  /** The contact's address, "" without one. */
  email: string;
}
