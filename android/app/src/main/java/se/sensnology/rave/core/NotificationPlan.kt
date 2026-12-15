package se.sensnology.rave.core

/**
 * Where a push goes among the app's notifications: its channel, its group and tag, and whether it
 * carries the launcher badge's number. Pure, so it can be tested without Android.
 *
 * **Groups.** Every kind has its own explicit group ([Kind.group]) with its own summary
 * ([SUMMARY_TAG]). Without them Android groups an app's notifications itself: before Android 15
 * once four or more are ungrouped, and since Android 15/16 ("forced grouping", seen on ColorOS as
 * `g:Aggregate_AlertingSection`) also children whose group has no summary and sparse groups. That
 * auto group mixes kinds: a calendar reminder stacked under chat lines. A summary per group, even
 * for one child, keeps each kind apart.
 *
 * **Badge.** Android has no badge API; launchers read it from notifications (see [UnreadBadge]):
 * - Launcher3 (Pixel, AOSP): every non-summary notification counts `max(1, number)`; group
 *   summaries are left out; the icon shows a dot, the number in the long-press menu.
 * - One UI: with "Show number" it adds up the same way (`number`, else 1), summaries left out.
 * - ColorOS/OxygenOS: "App icon badges → Numbers" (off by default) also adds up per notification.
 *
 * So only the mail notification sets a number (the total unread, mail and chat: [numberFor]); chat
 * rooms, reminders and tasks set none and so count as one each on launchers that add up. With two
 * chat rooms showing, such a launcher shows the total plus two: the trade-off for one notification
 * per room. (Setting a chat notification's number to 0 does not help: 0 means "not set", which
 * counts as one.) Without a mail notification showing, the badge is the number of notifications.
 */
object NotificationPlan {
    const val CHANNEL_MAIL = "mail"
    const val CHANNEL_CHAT = "chat"
    const val CHANNEL_CALENDAR = "calendar"
    const val CHANNEL_TASKS = "tasks"

    /** The tag of every group summary; the id tells them apart ([Kind.summaryId]). */
    const val SUMMARY_TAG = "rave-summary"

    /** Chat notifications' tags: this, then the room's key. */
    const val CHAT_TAG_PREFIX = "rave-chat-"

    /** Messages kept in a room's conversation notification. */
    const val MAX_CHAT_MESSAGES = 5

    /** Latest mails listed in the mail notification (#105). */
    const val MAX_MAIL_LINES = 5

    enum class Kind(val channel: String, val group: String, val summaryId: Int) {
        MAIL(CHANNEL_MAIL, "se.sensnology.rave.MAIL", 1),
        CHAT(CHANNEL_CHAT, "se.sensnology.rave.CHAT", 2),
        CALENDAR(CHANNEL_CALENDAR, "se.sensnology.rave.CALENDAR", 3),
        TASKS(CHANNEL_TASKS, "se.sensnology.rave.TASKS", 4),

        /** Test notifications and notices about the user's settings. */
        OTHER(CHANNEL_MAIL, "se.sensnology.rave.OTHER", 5),
    }

    fun kindOf(p: PushPayload): Kind = when (p.kind) {
        "reminder" -> Kind.CALENDAR
        "chat" -> Kind.CHAT
        "task" -> Kind.TASKS
        "test", "notice" -> Kind.OTHER
        else -> Kind.MAIL
    }

    /** The kind of a notification already showing, by its group (null: not one of ours, or older). */
    fun kindOfGroup(group: String?): Kind? = Kind.entries.firstOrNull { it.group == group }

    /**
     * The notification's tag (id 0): all mail shares [UnreadBadge.MAIL_TAG]; a chat room has its own
     * (by its key, else the server's tag); others keep the server's tag.
     */
    fun tagFor(p: PushPayload, kind: Kind = kindOf(p)): String = when (kind) {
        Kind.MAIL -> UnreadBadge.MAIL_TAG
        Kind.CHAT -> p.roomKey?.let { CHAT_TAG_PREFIX + it } ?: p.tag.ifEmpty { "rave-chat" }
        else -> p.tag.ifEmpty { "rave" }
    }

    /** The badge number a notification of [kind] sets: only mail's, and only a positive count. */
    fun numberFor(kind: Kind, unread: Int?): Int? = if (kind == Kind.MAIL) unread?.takeIf { it > 0 } else null

    /** What a group's summary should do once its children are as [children] says. */
    fun summaryNeeded(children: Int): Boolean = children > 0

    /**
     * The chat notifications (tag → room key) to remove after a badge push: all of them at 0
     * unread; else those whose room is not in [unreadRooms] (the rooms still unread), when the
     * server sent that list. Without it, none.
     */
    fun chatToCancel(showing: Map<String, String?>, unread: Int?, unreadRooms: List<String>?): List<String> = when {
        unread == 0 -> showing.keys.toList()
        unreadRooms == null -> emptyList()
        else -> showing.filter { (_, key) -> key != null && key !in unreadRooms }.keys.toList()
    }
}

/** A room's conversation notification: its latest messages, oldest first. */
object ChatHistory {
    /** [existing] with [new] at the end, keeping the last [max]. */
    fun <T> append(existing: List<T>, new: T, max: Int = NotificationPlan.MAX_CHAT_MESSAGES): List<T> =
        (existing + new).takeLast(max.coerceAtLeast(1))
}

/** The mail notification's lines (#105): the latest mails, newest first. */
object MailLines {
    /**
     * A push's own line: one mail is "Sender – Subject" (its title); several are the latest one,
     * which the server puts in the body.
     */
    fun lineOf(title: String, body: String, count: Int?): String =
        (if ((count ?: 1) > 1) body else title).ifBlank { title.ifBlank { body } }

    /** [previous] (null: nothing showing, start afresh) with [line] on top, at most [max]. */
    fun add(previous: List<String>?, line: String, max: Int = NotificationPlan.MAX_MAIL_LINES): List<String> =
        (listOf(line) + (previous ?: emptyList())).filter { it.isNotBlank() }.take(max.coerceAtLeast(1))
}

/** The signed picture paths in a payload (`/api/push/img/…`, see the server's push_images). */
object PushPicture {
    private val PATH = Regex("""^/api/push/img/[A-Za-z0-9_\-/]+$""")

    fun isSafePath(path: String?): Boolean = path != null && path.length <= 1024 && PATH.matches(path) && !path.contains("..")

    /** The URL to fetch [path] from at [origin], or null for anything that is not such a path. */
    fun url(origin: Origin?, path: String?): String? {
        if (origin == null || origin.scheme != "https" || !isSafePath(path)) return null
        return origin.url(path!!)
    }
}
