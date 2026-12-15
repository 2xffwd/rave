package se.sensnology.rave.core

import org.json.JSONException
import org.json.JSONObject
import java.time.Instant
import java.time.OffsetDateTime
import java.time.format.DateTimeParseException

/** Rave's Web Push payload (`backend/src/web_push.rs`, struct `Payload`). */
data class PushPayload(
    val title: String,
    val body: String,
    val tag: String,
    val hash: String,
    val kind: String?,
    val start: String?,
    val location: String?,
    /** The unread count for the icon badge (mail and `badge` pushes), when the server sends it. */
    val unread: Int? = null,
    /** How many new mails a mail push announces (`count`); null from older servers and for others. */
    val count: Int? = null,
) {
    val isReminder: Boolean get() = kind == "reminder"
    val isTest: Boolean get() = kind == "test"

    /** A count-only update (`kind: badge`): shows nothing. */
    val isBadge: Boolean get() = kind == "badge"

    companion object {
        fun parse(json: String): PushPayload? = try {
            val o = JSONObject(json)
            PushPayload(
                title = o.optString("title", "").take(500),
                body = o.optString("body", "").take(2000),
                tag = o.optString("tag", "").take(200),
                hash = o.optString("hash", "").let { if (BridgeProtocol.isSafeHash(it)) it else "" },
                kind = o.optString("kind", "").ifEmpty { null },
                start = o.optString("start", "").ifEmpty { null },
                location = o.optString("location", "").ifEmpty { null },
                unread = UnreadBadge.sane(o.opt("unread")),
                count = UnreadBadge.sane(o.opt("count")),
            )
        } catch (_: JSONException) {
            null
        }
    }
}

/** "In 10 min · 09:30 · Room 3", like the service worker's reminder body. */
object ReminderText {
    class Words(val now: String, val inMinutes: (Int) -> String, val inHours: (Double) -> String)

    fun parseStart(start: String?): Instant? {
        if (start.isNullOrEmpty()) return null
        return try {
            OffsetDateTime.parse(start).toInstant()
        } catch (_: DateTimeParseException) {
            try {
                Instant.parse(start)
            } catch (_: DateTimeParseException) {
                null
            }
        }
    }

    fun format(start: Instant, now: Instant, time: String, location: String?, words: Words): String {
        val mins = Math.round((start.toEpochMilli() - now.toEpochMilli()) / 60000.0).toInt()
        val whenText = when {
            mins <= 0 -> words.now
            mins < 60 -> words.inMinutes(mins)
            else -> words.inHours(Math.round(mins / 6.0) / 10.0)
        }
        return listOfNotNull(whenText, time, location?.takeIf { it.isNotBlank() }).joinToString(" · ")
    }
}

/** The file name from a Content-Disposition header (RFC 6266, `filename*` first). */
object ContentDisposition {
    fun fileName(header: String?): String? {
        if (header.isNullOrBlank()) return null
        val star = Regex("""filename\*\s*=\s*([^;]+)""", RegexOption.IGNORE_CASE).find(header)
        if (star != null) {
            val v = star.groupValues[1].trim().trim('"')
            val parts = v.split('\'', limit = 3)
            if (parts.size == 3 && parts[0].equals("UTF-8", ignoreCase = true)) {
                val decoded = Mailto.percentDecode(parts[2])
                if (decoded.isNotBlank()) return decoded
            }
        }
        val quoted = Regex("""filename\s*=\s*"((?:[^"\\]|\\.)*)"""", RegexOption.IGNORE_CASE).find(header)
        if (quoted != null) return quoted.groupValues[1].replace(Regex("""\\(.)"""), "$1").ifBlank { null }
        val plain = Regex("""filename\s*=\s*([^;\s]+)""", RegexOption.IGNORE_CASE).find(header)
        return plain?.groupValues?.get(1)?.ifBlank { null }
    }
}
