package se.sensnology.rave.push

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.service.notification.StatusBarNotification
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import se.sensnology.rave.MainActivity
import se.sensnology.rave.Prefs
import se.sensnology.rave.R
import se.sensnology.rave.core.PushPayload
import se.sensnology.rave.core.ReminderText
import se.sensnology.rave.core.UnreadBadge
import java.text.DateFormat
import java.text.NumberFormat
import java.time.Instant
import java.util.Date

/** Notification channels and the mail/calendar notifications. */
object Notifier {
    const val CHANNEL_MAIL = "mail"
    const val CHANNEL_CALENDAR = "calendar"
    const val CHANNEL_DOWNLOADS = "downloads"

    fun createChannels(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        nm.createNotificationChannels(
            listOf(
                NotificationChannel(CHANNEL_MAIL, context.getString(R.string.channel_mail), NotificationManager.IMPORTANCE_HIGH),
                NotificationChannel(
                    CHANNEL_CALENDAR,
                    context.getString(R.string.channel_calendar),
                    NotificationManager.IMPORTANCE_HIGH,
                ),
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
     * A decrypted Rave payload. Mail is left to the page while the app is in front (its count
     * still renumbers the badge); a `badge` push only renumbers. All mail shares one notification
     * ([UnreadBadge.MAIL_TAG]): its number is the unread count, for the badge (see [UnreadBadge]),
     * and its text says how many new messages came since it was last cleared or the app was open.
     */
    fun show(context: Context, payload: PushPayload) {
        val mail = !payload.isReminder && !payload.isTest
        if (payload.isBadge || (mail && AppState.activityResumed)) {
            applyUnread(context, payload.unread)
            return
        }
        val reminder = payload.isReminder
        val body = if (reminder) reminderBody(context, payload) else payload.body
        val tag = if (mail) UnreadBadge.MAIL_TAG else payload.tag.ifEmpty { "rave" }
        var title = payload.title.ifEmpty { context.getString(R.string.notification_new_mail) }
        var text = body
        var bigText = body
        val extras = Bundle()
        if (mail) {
            val current = mailNotification(context)
            val previous = UnreadBadge.previousNew(
                showing = current != null,
                stored = current?.notification?.extras?.takeIf { it.containsKey(UnreadBadge.EXTRA_NEW) }?.getInt(UnreadBadge.EXTRA_NEW),
                postedAt = current?.notification?.`when` ?: 0L,
                seenAt = Prefs(context).mailSeenAt,
            )
            val words = UnreadBadge.mailText(previous, payload.count, payload.title, body)
            if (words.stacked) {
                title = context.resources.getQuantityString(R.plurals.notification_new_messages, words.newCount, words.newCount)
                text = words.text
                bigText = words.bigText
            }
            extras.putInt(UnreadBadge.EXTRA_NEW, words.newCount)
        }
        val builder = NotificationCompat.Builder(context, if (reminder) CHANNEL_CALENDAR else CHANNEL_MAIL)
            .setSmallIcon(if (reminder) R.drawable.ic_stat_calendar else R.drawable.ic_stat_mail)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(bigText))
            .setCategory(if (reminder) NotificationCompat.CATEGORY_EVENT else NotificationCompat.CATEGORY_EMAIL)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setAutoCancel(true)
            .setOnlyAlertOnce(false)
            .setContentIntent(openIntent(context, payload.hash, tag.hashCode()))
            .addExtras(extras)
        if (mail && payload.unread != null) {
            // The badge's count, not shown in the notification's text. 0 (the new mail was read
            // meanwhile) leaves the number unset: shown as one.
            builder.setNumber(payload.unread)
        }
        notify(context, tag, builder)
    }

    /** The mail notification showing ([UnreadBadge.MAIL_TAG], id 0), if any. */
    private fun mailNotification(context: Context): StatusBarNotification? {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return null
        return try {
            nm.activeNotifications.firstOrNull {
                it.packageName == context.packageName && it.tag == UnreadBadge.MAIL_TAG && it.id == 0
            }
        } catch (_: RuntimeException) {
            null
        }
    }

    /**
     * A new unread count: 0 removes the mail notifications (and so the badge); otherwise the mail
     * notification showing is renumbered without sound or heads-up. None showing: nothing (Android
     * badges only through notifications).
     */
    fun applyUnread(context: Context, unread: Int?) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        val active = try {
            nm.activeNotifications.filter { it.packageName == context.packageName && it.notification.channelId == CHANNEL_MAIL }
        } catch (_: RuntimeException) {
            return
        }
        val current = active.firstOrNull { it.tag == UnreadBadge.MAIL_TAG && it.id == 0 }
        when (val action = UnreadBadge.plan(unread, current != null, current?.notification?.number ?: 0)) {
            UnreadBadge.Action.None -> Unit
            // Also the per-folder notifications of older versions.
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

/** Process-wide flags shared by the activity and the messaging service. */
object AppState {
    @Volatile
    var activityResumed: Boolean = false
}
