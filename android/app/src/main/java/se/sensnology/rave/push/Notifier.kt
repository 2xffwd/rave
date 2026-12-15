package se.sensnology.rave.push

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.service.notification.StatusBarNotification
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.Person
import androidx.core.content.ContextCompat
import androidx.core.graphics.drawable.IconCompat
import se.sensnology.rave.MainActivity
import se.sensnology.rave.Prefs
import se.sensnology.rave.R
import se.sensnology.rave.core.ChatHistory
import se.sensnology.rave.core.MailLines
import se.sensnology.rave.core.NotificationPlan
import se.sensnology.rave.core.NotificationPlan.Kind
import se.sensnology.rave.core.PushPayload
import se.sensnology.rave.core.ReminderText
import se.sensnology.rave.core.UnreadBadge
import java.text.DateFormat
import java.text.NumberFormat
import java.time.Instant
import java.util.Date

/**
 * Notification channels and the notifications pushes show. Where each goes (channel, group, tag,
 * badge number) is decided by [NotificationPlan]; see there for the grouping and badge trade-offs.
 * - Mail: one notification ([UnreadBadge.MAIL_TAG]) that carries the badge's number and lists the
 *   latest mails. (#105, one notification per mail, would break that single badge carrier: on
 *   Launcher3 and One UI the badge would become the number of mails showing, and a read elsewhere
 *   would need the read UIDs in the ~2 KB badge push. See [UnreadBadge].)
 * - Chat: one conversation per room (`MessagingStyle`), with the senders' pictures and picture
 *   thumbnails when the server sends them ([PushPictures]); removed when the room is read elsewhere.
 * - Calendar, tasks and the rest: one per server tag.
 * Each kind has its own group and summary, so the system does not stack kinds together.
 */
object Notifier {
    const val CHANNEL_MAIL = NotificationPlan.CHANNEL_MAIL
    const val CHANNEL_CHAT = NotificationPlan.CHANNEL_CHAT
    const val CHANNEL_CALENDAR = NotificationPlan.CHANNEL_CALENDAR
    const val CHANNEL_TASKS = NotificationPlan.CHANNEL_TASKS
    const val CHANNEL_DOWNLOADS = "downloads"

    /** Extra on the mail notification: the lines it lists, newest first. */
    private const val EXTRA_LINES = "se.sensnology.rave.MAIL_LINES"

    /** Extra on a chat notification: its room's key, matched against badge pushes' `rooms`. */
    private const val EXTRA_ROOM_KEY = "se.sensnology.rave.ROOM_KEY"

    fun createChannels(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        nm.createNotificationChannels(
            listOf(
                NotificationChannel(CHANNEL_MAIL, context.getString(R.string.channel_mail), NotificationManager.IMPORTANCE_HIGH),
                NotificationChannel(CHANNEL_CHAT, context.getString(R.string.channel_chat), NotificationManager.IMPORTANCE_HIGH),
                NotificationChannel(
                    CHANNEL_CALENDAR,
                    context.getString(R.string.channel_calendar),
                    NotificationManager.IMPORTANCE_HIGH,
                ),
                NotificationChannel(CHANNEL_TASKS, context.getString(R.string.channel_tasks), NotificationManager.IMPORTANCE_DEFAULT),
                NotificationChannel(
                    CHANNEL_DOWNLOADS,
                    context.getString(R.string.channel_downloads),
                    NotificationManager.IMPORTANCE_LOW,
                ),
            ),
        )
    }

    fun canNotify(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return false
        }
        return NotificationManagerCompat.from(context).areNotificationsEnabled()
    }

    /** Opens the app at [hash] (or its start page); a direct activity intent, no trampoline. */
    fun openIntent(context: Context, hash: String, requestCode: Int): PendingIntent {
        val intent = Intent(context, MainActivity::class.java)
            .setAction(MainActivity.ACTION_OPEN)
            .putExtra(MainActivity.EXTRA_HASH, hash)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        return PendingIntent.getActivity(
            context,
            requestCode,
            intent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
    }

    /**
     * A decrypted Rave payload. A `badge` push only renumbers (and removes chats read elsewhere);
     * mail, chat and task pushes are left to the page while the app is in front (their count
     * still renumbers the badge). Runs on the messaging service's thread: pictures are fetched here.
     */
    fun show(context: Context, payload: PushPayload) {
        if (payload.isBadge) {
            applyBadge(context, payload.unread, payload.rooms)
            return
        }
        val kind = NotificationPlan.kindOf(payload)
        if (kind != Kind.CALENDAR && !payload.isTest && AppState.activityResumed) {
            applyUnread(context, payload.unread)
            return
        }
        when (kind) {
            Kind.MAIL -> showMail(context, payload)
            Kind.CHAT -> showChat(context, payload)
            else -> showOther(context, payload, kind)
        }
    }

    /** The one mail notification: the badge's number, the new mails since it was cleared, their lines. */
    private fun showMail(context: Context, payload: PushPayload) {
        val tag = UnreadBadge.MAIL_TAG
        val pictures = PushPictures.fetch(context, payload.avatar, null)
        val current = active(context).firstOrNull { it.tag == tag && it.id == 0 }
        val previous = UnreadBadge.previousNew(
            showing = current != null,
            stored = current?.notification?.extras?.takeIf { it.containsKey(UnreadBadge.EXTRA_NEW) }?.getInt(UnreadBadge.EXTRA_NEW),
            postedAt = current?.notification?.`when` ?: 0L,
            seenAt = Prefs(context).mailSeenAt,
        )
        val words = UnreadBadge.mailText(previous, payload.count, payload.title, payload.body)
        val earlierLines = if (previous == null) null else current?.notification?.extras?.getStringArray(EXTRA_LINES)?.toList()
        val lines = MailLines.add(earlierLines, MailLines.lineOf(payload.title, payload.body, payload.count))
        var title = payload.title.ifEmpty { context.getString(R.string.notification_new_mail) }
        var text = payload.body
        val style: NotificationCompat.Style
        if (words.stacked) {
            title = context.resources.getQuantityString(R.plurals.notification_new_messages, words.newCount, words.newCount)
            text = words.text
            style = NotificationCompat.InboxStyle().setBigContentTitle(title).also { s -> lines.forEach { s.addLine(it) } }
        } else {
            style = NotificationCompat.BigTextStyle().bigText(payload.body)
        }
        val extras = Bundle().apply {
            putInt(UnreadBadge.EXTRA_NEW, words.newCount)
            putStringArray(EXTRA_LINES, lines.toTypedArray())
        }
        val builder = base(context, Kind.MAIL, tag, payload.hash)
            .setSmallIcon(R.drawable.ic_stat_mail)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(style)
            .setCategory(NotificationCompat.CATEGORY_EMAIL)
            .addExtras(extras)
        pictures.avatar?.let { builder.setLargeIcon(it) }
        // The badge's count, not shown in the text. 0 (read meanwhile) leaves it unset: shown as one.
        NotificationPlan.numberFor(Kind.MAIL, payload.unread)?.let { builder.setNumber(it) }
        post(context, Kind.MAIL, tag, builder)
    }

    /**
     * A chat message onto its room's conversation: the room's earlier messages (since the app was
     * last open) and this one, the last [NotificationPlan.MAX_CHAT_MESSAGES]. No badge number.
     */
    private fun showChat(context: Context, payload: PushPayload) {
        val tag = NotificationPlan.tagFor(payload, Kind.CHAT)
        val pictures = PushPictures.fetch(context, payload.avatar, payload.image)
        val current = active(context).firstOrNull { it.tag == tag && it.id == 0 }
        val earlier = if (current == null || current.notification.`when` <= Prefs(context).mailSeenAt) {
            emptyList()
        } else {
            NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(current.notification)?.messages.orEmpty()
        }
        val senderName = payload.sender ?: payload.title
        val sender = Person.Builder()
            .setName(senderName)
            .setKey(payload.senderKey ?: senderName)
            .apply { pictures.avatar?.let { setIcon(IconCompat.createWithBitmap(it)) } }
            .build()
        val message = NotificationCompat.MessagingStyle.Message(payload.body, System.currentTimeMillis(), sender)
        pictures.image?.let { message.setData("image/jpeg", it) }
        val me = Person.Builder().setName(context.getString(R.string.notification_you)).setKey("me").build()
        val style = NotificationCompat.MessagingStyle(me)
            .setGroupConversation(payload.group)
            .setConversationTitle(if (payload.group) payload.room else null)
        ChatHistory.append(earlier, message).forEach { style.addMessage(it) }
        val builder = base(context, Kind.CHAT, tag, payload.hash)
            .setSmallIcon(R.drawable.ic_stat_mail)
            .setContentTitle(payload.title)
            .setContentText(payload.body)
            .setStyle(style)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .addExtras(Bundle().apply { payload.roomKey?.let { putString(EXTRA_ROOM_KEY, it) } })
        // No number: the badge stays with the mail notification, renumbered here.
        post(context, Kind.CHAT, tag, builder)
        payload.unread?.takeIf { it > 0 }?.let { applyUnread(context, it) }
    }

    /** A calendar reminder, a board's notice, a test or a notice: one per server tag. */
    private fun showOther(context: Context, payload: PushPayload, kind: Kind) {
        val reminder = kind == Kind.CALENDAR
        val body = if (reminder) reminderBody(context, payload) else payload.body
        val tag = NotificationPlan.tagFor(payload, kind)
        val builder = base(context, kind, tag, payload.hash)
            .setSmallIcon(if (reminder) R.drawable.ic_stat_calendar else R.drawable.ic_stat_mail)
            .setContentTitle(payload.title.ifEmpty { context.getString(R.string.app_name) })
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setCategory(if (reminder) NotificationCompat.CATEGORY_EVENT else NotificationCompat.CATEGORY_REMINDER)
        post(context, kind, tag, builder)
    }

    private fun base(context: Context, kind: Kind, tag: String, hash: String): NotificationCompat.Builder =
        NotificationCompat.Builder(context, kind.channel)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setAutoCancel(true)
            .setOnlyAlertOnce(false)
            .setGroup(kind.group)
            .setContentIntent(openIntent(context, hash, tag.hashCode()))
            // Swiped away: the group's summary goes with its last child.
            .setDeleteIntent(dismissedIntent(context))

    private fun dismissedIntent(context: Context): PendingIntent = PendingIntent.getBroadcast(
        context,
        0,
        Intent(context, NotificationDismissed::class.java),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    /** Post a child and its group's summary. */
    private fun post(context: Context, kind: Kind, tag: String, builder: NotificationCompat.Builder) {
        notify(context, tag, builder)
        refreshSummary(context, kind, posted = tag)
    }

    /** This app's notifications showing (none when they cannot be read). */
    private fun active(context: Context): List<StatusBarNotification> {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return emptyList()
        return try {
            nm.activeNotifications.filter { it.packageName == context.packageName }
        } catch (_: RuntimeException) {
            emptyList()
        }
    }

    private fun isSummary(sbn: StatusBarNotification): Boolean = sbn.notification.flags and Notification.FLAG_GROUP_SUMMARY != 0

    /** Remove the summaries left without children (a child opened, swiped away or read). */
    fun tidySummaries(context: Context) {
        val showing = active(context)
        val nm = NotificationManagerCompat.from(context)
        for (s in showing.filter { isSummary(it) && it.tag == NotificationPlan.SUMMARY_TAG }) {
            val group = s.notification.group
            if (showing.none { !isSummary(it) && it.notification.group == group }) nm.cancel(s.tag, s.id)
        }
    }

    /**
     * Post or remove [kind]'s group summary, by its children: those showing ([posted] just now
     * counts, the [cancelled] ones do not; the list of active notifications lags behind).
     */
    private fun refreshSummary(context: Context, kind: Kind, posted: String? = null, cancelled: Set<String> = emptySet()) {
        val children = active(context)
            .filter { !isSummary(it) && it.notification.group == kind.group && it.tag !in cancelled }
            .map { it.tag }
            .toSet() + listOfNotNull(posted)
        if (!NotificationPlan.summaryNeeded(children.size)) {
            NotificationManagerCompat.from(context).cancel(NotificationPlan.SUMMARY_TAG, kind.summaryId)
            return
        }
        val (name, icon, hash) = when (kind) {
            Kind.MAIL -> Triple(R.string.channel_mail, R.drawable.ic_stat_mail, "#/mail/INBOX")
            Kind.CHAT -> Triple(R.string.channel_chat, R.drawable.ic_stat_mail, "#/chat")
            Kind.CALENDAR -> Triple(R.string.channel_calendar, R.drawable.ic_stat_calendar, "#/calendar")
            Kind.TASKS -> Triple(R.string.channel_tasks, R.drawable.ic_stat_mail, "#/tasks")
            Kind.OTHER -> Triple(R.string.app_name, R.drawable.ic_stat_mail, "")
        }
        // No number: Launcher3 and One UI leave summaries out of the badge (see NotificationPlan).
        val summary = NotificationCompat.Builder(context, kind.channel)
            .setSmallIcon(icon)
            .setContentTitle(context.getString(name))
            .setGroup(kind.group)
            .setGroupSummary(true)
            .setGroupAlertBehavior(NotificationCompat.GROUP_ALERT_CHILDREN)
            .setOnlyAlertOnce(true)
            .setAutoCancel(true)
            .setContentIntent(openIntent(context, hash, NotificationPlan.SUMMARY_TAG.hashCode() + kind.summaryId))
        if (!canNotify(context)) return
        try {
            NotificationManagerCompat.from(context).notify(NotificationPlan.SUMMARY_TAG, kind.summaryId, summary.build())
        } catch (_: SecurityException) {
            // Permission withdrawn between the check and the call.
        }
    }

    /**
     * A badge push: the new unread count ([applyUnread]), and the chat notifications of rooms no
     * longer unread ([rooms]: the keys of those still unread; null: not known, none removed).
     */
    fun applyBadge(context: Context, unread: Int?, rooms: List<String>?) {
        applyUnread(context, unread)
        val chats = active(context).filter { !isSummary(it) && it.notification.channelId == CHANNEL_CHAT }
        val showing = chats.associate { it.tag to it.notification.extras.getString(EXTRA_ROOM_KEY) }
        val cancel = NotificationPlan.chatToCancel(showing, unread, rooms).toSet()
        if (cancel.isEmpty()) return
        val nm = NotificationManagerCompat.from(context)
        cancel.forEach { nm.cancel(it, 0) }
        refreshSummary(context, Kind.CHAT, cancelled = cancel)
    }

    /**
     * A new unread count: 0 removes the mail and chat notifications (and so the badge); otherwise
     * the mail notification showing is renumbered without sound or heads-up. None showing: nothing
     * (Android badges only through notifications).
     */
    fun applyUnread(context: Context, unread: Int?) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        val active = active(context).filter { it.notification.channelId == CHANNEL_MAIL || it.notification.channelId == CHANNEL_CHAT }
        val current = active.firstOrNull { it.tag == UnreadBadge.MAIL_TAG && it.id == 0 }
        when (val action = UnreadBadge.plan(unread, current != null, current?.notification?.number ?: 0)) {
            UnreadBadge.Action.None -> Unit
            // Also the per-folder notifications of older versions, and the summaries.
            UnreadBadge.Action.Cancel -> active.forEach { nm.cancel(it.tag, it.id) }
            is UnreadBadge.Action.Renumber -> {
                if (current == null || !canNotify(context)) return
                val updated = Notification.Builder.recoverBuilder(context, current.notification)
                    .setNumber(action.count)
                    .setOnlyAlertOnce(true)
                    .build()
                try {
                    nm.notify(UnreadBadge.MAIL_TAG, 0, updated)
                } catch (_: SecurityException) {
                    // Permission withdrawn between the check and the call.
                }
            }
        }
    }

    fun notify(context: Context, tag: String, builder: NotificationCompat.Builder) {
        if (!canNotify(context)) return
        try {
            NotificationManagerCompat.from(context).notify(tag, 0, builder.build())
        } catch (_: SecurityException) {
            // Permission withdrawn between the check and the call.
        }
    }

    private fun reminderBody(context: Context, payload: PushPayload): String {
        val start = ReminderText.parseStart(payload.start) ?: return payload.body
        val time = DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(start.toEpochMilli()))
        val words = ReminderText.Words(
            now = context.getString(R.string.reminder_now),
            inMinutes = { context.getString(R.string.reminder_in_minutes, it) },
            inHours = {
                val nf = NumberFormat.getNumberInstance().apply { maximumFractionDigits = 1 }
                context.getString(R.string.reminder_in_hours, nf.format(it))
            },
        )
        return ReminderText.format(start, Instant.now(), time, payload.location, words)
    }
}

/** A notification of ours was swiped away: its group's summary may now stand alone. */
class NotificationDismissed : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        Notifier.tidySummaries(context.applicationContext)
    }
}

/** Process-wide flags shared by the activity and the messaging service. */
object AppState {
    @Volatile
    var activityResumed: Boolean = false
}
