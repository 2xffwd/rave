package se.sensnology.rave.core

/**
 * The unread count on the launcher icon. Android has no badge API: launchers draw the icon badge
 * from the app's notifications. Launcher3 (Pixel and AOSP-based launchers) counts every
 * non-summary notification as `max(1, notification.number)` and ignores group summaries; OEM
 * launchers that show numbers (ColorOS/OxygenOS, One UI, MIUI) sum `notification.number` too. So
 * the app keeps **one** mail notification (tag [MAIL_TAG]) whose number is the unread count:
 * every launcher then shows that count (or a dot, where it shows no numbers). A group with a
 * numbered summary and children numbered 0 would show the number of children on Launcher3.
 *
 * The number is the badge's only carrier, so it stays the total unread (mail and chat); what the
 * notification *says* is the new messages since it was last cleared or opened ([mailText]): a
 * push to the one showing adds its own to the count kept in [EXTRA_NEW] ("3 new messages").
 */
object UnreadBadge {
    /** The single mail notification's tag (id 0). */
    const val MAIL_TAG = "rave-mail"

    /** Extra on the mail notification: the new messages it stands for since it was last cleared. */
    const val EXTRA_NEW = "se.sensnology.rave.NEW_COUNT"

    /** Beyond this the count of new messages stops growing. */
    const val MAX_NEW = 9999

    /**
     * What the mail notification says after a push. Not [stacked] (nothing was showing): the push
     * alone, its title and [text] as the server worded them. [stacked]: the title is "[newCount]
     * new messages" and [text] the latest push's title (its body too in [bigText]). [newCount] goes
     * in [EXTRA_NEW] either way.
     */
    data class MailText(val stacked: Boolean, val newCount: Int, val text: String, val bigText: String)

    /**
     * [previous]: the new messages the showing mail notification stands for, null when none is
     * showing (cleared, opened, or never shown). [count]: the push's own new mails, one when it
     * does not say (chat, a snoozed mail, older servers).
     */
    fun mailText(previous: Int?, count: Int?, title: String, body: String): MailText {
        val added = count?.takeIf { it > 0 } ?: 1
        val newCount = ((previous?.coerceAtLeast(0) ?: 0).toLong() + added).coerceAtMost(MAX_NEW.toLong()).toInt()
        if (previous == null) return MailText(false, newCount, body, body)
        val latest = title.ifBlank { body }
        val full = listOf(title, body).filter { it.isNotBlank() }.joinToString("\n")
        return MailText(true, newCount, latest, full)
    }

    /**
     * The new messages a showing mail notification stands for, as [mailText] adds to them: its
     * [EXTRA_NEW] ([stored]; one from app versions that kept none), or null when none is showing
     * ([showing] false) or it was last posted ([postedAt], its `when`) before the app was last in
     * front ([seenAt]): those were seen there.
     */
    fun previousNew(showing: Boolean, stored: Int?, postedAt: Long, seenAt: Long): Int? = when {
        !showing || postedAt <= seenAt -> null
        else -> (stored ?: 1).coerceAtLeast(0)
    }

    sealed class Action {
        /** Nothing to do (no mail notification showing: Android cannot badge without one). */
        data object None : Action()

        /** Unread is 0: remove the mail notifications, so the badge goes. */
        data object Cancel : Action()

        /** Renumber the showing mail notification, silently. */
        data class Renumber(val count: Int) : Action()
    }

    /**
     * What a new count (a `badge` push, the page's `unread`, a mail push while the app is in
     * front) does to the notifications: [showing] is whether the mail notification is up,
     * [current] its number.
     */
    fun plan(unread: Int?, showing: Boolean, current: Int): Action = when {
        unread == null || unread < 0 -> Action.None
        unread == 0 -> Action.Cancel
        !showing || unread == current -> Action.None
        else -> Action.Renumber(unread)
    }

    /** A count from a payload or the page: a sane non-negative number, or null. */
    fun sane(value: Any?): Int? = when (value) {
        is Int -> value.takeIf { it >= 0 }
        is Long -> value.takeIf { it in 0..Int.MAX_VALUE }?.toInt()
        is Double -> value.takeIf { it >= 0 && it <= Int.MAX_VALUE && it == Math.floor(it) }?.toInt()
        else -> null
    }

    /**
     * ColorOS and OxygenOS (one system since 2021; also realme UI) show no icon badge until the
     * user ticks "App icon badges" in the app's notification settings, which an app cannot do.
     */
    fun needsBadgeSettingTip(manufacturer: String?): Boolean =
        manufacturer?.trim()?.lowercase() in setOf("oneplus", "oppo", "realme")
}
