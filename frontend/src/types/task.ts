/** Tasks (backend routes/tasks.rs): Rave's own lists, CalDAV (VTODO) and Google Tasks lists, and boards shared over chat (Matrix). */

export type TaskListKind = "local" | "caldav" | "google" | "matrix";

/** A role on a shared board (from the room's power levels). */
export type BoardMemberRole = "owner" | "manager" | "member" | "viewer";

/** A shared board: its room and what the user may do there. */
export interface TaskListShared {
  /** The chat account the board is on. */
  account: "main" | "external";
  room_id: string;
  /** The user's Matrix ID on that account. */
  user_id: string;
  role: BoardMemberRole;
  members: number;
  /** Change notices are posted to the board's room. */
  notices: boolean;
  can_manage: boolean;
  can_invite: boolean;
  can_set_roles: boolean;
  /** Made with a newer Rave: read-only here. */
  newer_format: boolean;
  /** Changes the chat server has not confirmed yet. */
  pending: number;
  /** The whole board has been read at least once. */
  loaded: boolean;
  /** Cards (not archived) someone else changed since the user last looked (backend tasks::seen). */
  changed?: number;
  /** A list shared as this board whose cards are still going out: how many of all are sent. */
  sharing?: { sent: number; total: number } | null;
}

export interface TaskListFeatures {
  /** VTODO PRIORITY (not in Google Tasks). */
  priority: boolean;
  /** A time of day on the due date (Google Tasks keeps dates only). */
  due_time: boolean;
  /** Reminders (VALARM; not in Google Tasks). */
  reminders: boolean;
}

export interface TaskList {
  id: number;
  name: string;
  /** Palette name, as the calendar's colours ("blue", "green"...). */
  color: string;
  kind: TaskListKind;
  account_id: number | null;
  /** The account's name, or the Google address. */
  account: string | null;
  can_write: boolean;
  /** Open (not completed) tasks. */
  open: number;
  /** A list that was synced and is kept in Rave on its own now ("X (from Y)"). */
  detached: boolean;
  features: TaskListFeatures;
  /** What the list opens as. */
  view: TaskListView;
  /** A shared board (kind "matrix"). */
  shared?: TaskListShared | null;
}

export type TaskListView = "list" | "board";

export interface TaskMailLink {
  /** Raw IMAP folder name. */
  folder: string;
  uid: number;
  message_id: string | null;
}

export interface Task {
  id: string;
  list_id: number;
  uid: string;
  title: string;
  notes: string;
  /** "YYYY-MM-DD" when due_all_day, else the wall time "YYYY-MM-DDTHH:MM:SS" in due_zone. */
  due: string | null;
  due_all_day: boolean;
  due_zone: string | null;
  /** 0 none; 1-4 high, 5 medium, 6-9 low. */
  priority: number;
  completed: boolean;
  completed_at: string | null;
  parent_id: string | null;
  /** Minutes before due (all-day: before 00:00 of that day). */
  reminder_minutes: number | null;
  mail: TaskMailLink | null;
  created_at: string | null;
  updated_at: string | null;
  can_write: boolean;
  position: number;
  /** Who it is assigned to: Matrix IDs on a shared board, "me" (the user) on any other list. */
  assignees: string[];
  /** Assigned to the user (on a shared board: their Matrix ID there). */
  assigned_to_me: boolean;
  /** The card's number on its list's board (#12); null on a shared card no one numbered yet. */
  number?: number | null;
  /** Label ids (the board's `labels` define them). */
  labels?: string[];
  /** The milestone's id (the board's `milestones`). */
  milestone?: string | null;
  /** Links to other cards of its list, both sides (backend tasks::links). */
  links?: TaskLink[];
  /** Blocked by a card that is not done. */
  blocked?: boolean;
  /** Its comments (deleted ones not counted). */
  comment_count?: number;
  /** When the newest comment was written (RFC 3339, UTC); null: none. */
  last_comment_at?: string | null;
  /** A shared card someone else changed since the user last looked (backend tasks::seen). */
  change?: TaskChange | null;
}

/** What someone else (another member, or an agent with the user's account) changed on a shared card since the user last looked. */
export interface TaskChange {
  /** Made since. */
  new: boolean;
  /** Assigned to the user. */
  assigned: boolean;
  /** Moved: the column (id) it was in before. */
  moved_from: string | null;
  /** New comments. */
  comments: number;
  /** Other fields changed. */
  edited: boolean;
  /** Who made the latest of these changes (Matrix ID). */
  by: string;
  /** An agent did, with the user's own account. */
  agent: boolean;
  /** When (ms). */
  at: number;
}

export type TaskLinkType = "blocked_by" | "blocks" | "related";

/** A link to another card of the list, as a task shows it. */
export interface TaskLink {
  type: TaskLinkType;
  /** The other card's number (#12). */
  card: number;
  /** The other card's task id. */
  id: string;
  title: string;
  done: boolean;
}

export interface TaskInput {
  chat_reminder?: boolean;
  list_id: number;
  title: string;
  notes?: string;
  due?: string | null;
  due_all_day?: boolean;
  due_zone?: string | null;
  priority?: number;
  parent_id?: string | null;
  reminder_minutes?: number | null;
  mail?: { folder_id: string; uid: number };
}

export type TaskPatch = Partial<
  Pick<
    Task,
    "title" | "notes" | "due" | "due_all_day" | "due_zone" | "priority" | "completed" | "parent_id" | "reminder_minutes" | "list_id"
  >
> & {
  /** Matrix IDs of a shared board's members, or "me"; [] or null: no one. */
  assignees?: string[] | null;
  /** Label ids (or names); [] or null: none. */
  labels?: string[] | null;
  /** A milestone id (or name); null: none. */
  milestone?: string | null;
  /** All its links to other cards of its list; [] or null: none. */
  links?: { type: TaskLinkType; card: number }[] | null;
  /** Labels to add and to take away, on its labels as the server has them (others' changes stay); not with `labels`. */
  labels_add?: string[];
  labels_remove?: string[];
  /** Links to add and to take away, as for labels; not with `links`. */
  links_add?: { type: TaskLinkType; card: number }[];
  links_remove?: { type: TaskLinkType; card: number }[];
};

/** One list on an account's card (CalDAV or Google). */
export interface AccountTaskList {
  id: number;
  name: string;
  can_write?: boolean;
  tasks: number;
  enabled: boolean;
}

export interface AccountTasksView {
  enabled: boolean;
  status: "pending" | "ok" | "error" | "needs_scope" | null;
  error: string | null;
  /** Google: `api_disabled` (the Tasks API is off in the Cloud project; `error_detail` is the console page that enables it). */
  error_code?: string | null;
  error_detail?: string | null;
  last_ok_at: number | null;
  lists: AccountTaskList[];
}

/** A board column's meaning in VTODO terms (its cards' STATUS). */
export type BoardRole = "todo" | "in_progress" | "done" | "cancelled";

export interface BoardColumn {
  id: string;
  /** Empty on a column with a role: named after the role in the language shown. */
  name: string;
  role?: BoardRole;
}

/** A card: the task and its place on the board. */
export interface BoardCard extends Task {
  column: string;
  /** Fractional index; "" for a card never moved (it follows the list's own order). */
  order_key: string;
  /** Left off the board (still in the list). */
  archived: boolean;
  /** A shared board's card with changes the chat server has not confirmed yet. */
  pending?: boolean;
}

/** A list shown as a board (`GET /api/tasks/lists/{id}/board`). */
export interface Board {
  list_id: number;
  kind: TaskListKind;
  can_write: boolean;
  view: TaskListView;
  format: number;
  columns: BoardColumn[];
  /** No layout saved yet: the default columns. */
  default: boolean;
  /** Column by column, each in board order; archived cards included. */
  cards: BoardCard[];
  /** A shared board. */
  shared?: TaskListShared | null;
  /** The board's labels and milestones (backend tasks::marks). */
  labels?: BoardLabel[];
  milestones?: BoardMilestone[];
}

/** The colours a label can have (backend tasks::marks::LABEL_COLORS). */
export type LabelColor = "gray" | "blue" | "red" | "green" | "yellow" | "purple" | "pink" | "orange" | "teal";

export interface BoardLabel {
  id: string;
  name: string;
  color: LabelColor;
}

/** A release: a label with a date and a state. */
export interface BoardMilestone {
  id: string;
  name: string;
  /** "YYYY-MM-DD": planned for, or released on. */
  date?: string | null;
  state: "open" | "released";
}

/** As the editors send them (no id: a new one). */
export interface BoardLabelInput {
  id?: string;
  name: string;
  color: LabelColor;
}

export interface BoardMilestoneInput {
  id?: string;
  name: string;
  date?: string | null;
  state: "open" | "released";
}

/** An invitation to a shared board (`GET /api/tasks/boards/invites`). */
export interface BoardInvite {
  room: string;
  name: string | null;
  inviter: string | null;
  inviter_name: string | null;
  account: "main" | "external";
  homeserver: string | null;
}

/** Someone on a shared board, or invited to it. */
export interface BoardMember {
  user_id: string;
  name: string | null;
  membership: "join" | "invite";
  level: number;
  role: BoardMemberRole;
  me: boolean;
}

export interface BoardMembers {
  members: BoardMember[];
  can_invite: boolean;
  can_remove: boolean;
  can_set_roles: boolean;
}

/** A column as the layout editor sends it (no id: a new column). */
export interface BoardColumnInput {
  id?: string;
  name: string;
  role?: BoardRole;
}
