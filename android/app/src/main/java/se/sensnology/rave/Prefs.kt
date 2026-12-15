package se.sensnology.rave

import android.annotation.SuppressLint
import android.content.Context
import android.content.SharedPreferences
import se.sensnology.rave.core.Origin
import se.sensnology.rave.core.PendingSignIn
import java.util.UUID

/** The app's own small settings. Not backed up (allowBackup=false). */
class Prefs(context: Context) {
    private val sp: SharedPreferences = context.applicationContext.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    var origin: Origin?
        get() = Origin.of(sp.getString(KEY_ORIGIN, null))?.takeIf { it.scheme == "https" }
        set(value) = sp.edit().putString(KEY_ORIGIN, value?.toString()).apply()

    /** The Rave server's `native_push_relay`, from its last health answer. */
    var relayUrl: String?
        get() = sp.getString(KEY_RELAY, null)
        set(value) = sp.edit().putString(KEY_RELAY, value).apply()

    /** Stable per install and server; the Rave server keys this device's push registration on it. */
    val deviceId: String
        get() = sp.getString(KEY_DEVICE_ID, null) ?: UUID.randomUUID().toString().also {
            sp.edit().putString(KEY_DEVICE_ID, it).apply()
        }

    /** The page turned push on and the server accepted the registration. */
    var pushEnabled: Boolean
        get() = sp.getBoolean(KEY_PUSH, false)
        set(value) = sp.edit().putBoolean(KEY_PUSH, value).apply()

    /** The FCM token rotated while no page was there to pass the new registration on. */
    var reregisterPending: Boolean
        get() = sp.getBoolean(KEY_REREGISTER, false)
        set(value) = sp.edit().putBoolean(KEY_REREGISTER, value).apply()

    /** When the server last accepted this device's push registration (epoch ms; 0: never). */
    var pushRegisteredAt: Long
        get() = sp.getLong(KEY_PUSH_REGISTERED_AT, 0L)
        set(value) = sp.edit().putLong(KEY_PUSH_REGISTERED_AT, value).apply()

    /** SHA-256 of the FCM token last handed to the relay, so its own rotation is not news. */
    var pushTokenHash: String?
        get() = sp.getString(KEY_PUSH_TOKEN_HASH, null)
        set(value) = sp.edit().putString(KEY_PUSH_TOKEN_HASH, value).apply()

    /**
     * The OAuth sign-in the app opened in a Custom Tab, kept on disk: the process may be killed
     * while the browser is in front.
     */
    var pendingSignIn: PendingSignIn?
        get() {
            val state = sp.getString(KEY_SIGNIN_STATE, null) ?: return null
            return PendingSignIn(state, sp.getLong(KEY_SIGNIN_AT, 0L))
        }
        @SuppressLint("ApplySharedPref") // a bounce may arrive in a new process right after
        set(value) {
            sp.edit().apply {
                if (value == null) {
                    remove(KEY_SIGNIN_STATE).remove(KEY_SIGNIN_AT)
                } else {
                    putString(KEY_SIGNIN_STATE, value.state).putLong(KEY_SIGNIN_AT, value.startedAt)
                }
            }.commit()
        }

    /** Wipe all WebView data before the next WebView is made (set by "Change server"). */
    var wipeWebViewPending: Boolean
        get() = sp.getBoolean(KEY_WIPE, false)
        @SuppressLint("ApplySharedPref") // must be on disk before the process restarts
        set(value) {
            sp.edit().putBoolean(KEY_WIPE, value).commit()
        }

    /** The WebView version last warned about, so the warning is shown once per version. */
    var warnedWebView: String?
        get() = sp.getString(KEY_WARNED_WEBVIEW, null)
        set(value) = sp.edit().putString(KEY_WARNED_WEBVIEW, value).apply()

    /** The one-time tip about "App icon badges" (ColorOS/OxygenOS) was shown. */
    var badgeTipShown: Boolean
        get() = sp.getBoolean(KEY_BADGE_TIP, false)
        set(value) = sp.edit().putBoolean(KEY_BADGE_TIP, value).apply()

    /** The one-time question about notifications after the first sign-in was shown (or not needed). */
    var pushOffered: Boolean
        get() = sp.getBoolean(KEY_PUSH_OFFERED, false)
        set(value) = sp.edit().putBoolean(KEY_PUSH_OFFERED, value).apply()

    /**
     * When the app was last in front (ms): mail notified before then was seen there, so the mail
     * notification counts new messages afresh (see UnreadBadge.previousNew).
     */
    var mailSeenAt: Long
        get() = sp.getLong(KEY_MAIL_SEEN_AT, 0L)
        set(value) = sp.edit().putLong(KEY_MAIL_SEEN_AT, value).apply()

    /** The push receiver keys, wrapped by a Keystore key (see PushKeys). */
    fun getRaw(key: String): String? = sp.getString(key, null)
    fun putRaw(key: String, value: String?) {
        sp.edit().putString(key, value).apply()
    }

    /** Everything about the server; the WebView wipe flag survives. */
    @SuppressLint("ApplySharedPref") // must be on disk before the process restarts
    fun resetServer() {
        val wipe = wipeWebViewPending
        sp.edit().clear().putBoolean(KEY_WIPE, wipe).commit()
    }

    companion object {
        private const val FILE = "rave"
        private const val KEY_ORIGIN = "origin"
        private const val KEY_RELAY = "relay_url"
        private const val KEY_DEVICE_ID = "device_id"
        private const val KEY_PUSH = "push_enabled"
        private const val KEY_WIPE = "wipe_webview"
        private const val KEY_REREGISTER = "reregister_pending"
        private const val KEY_WARNED_WEBVIEW = "warned_webview"
        private const val KEY_PUSH_REGISTERED_AT = "push_registered_at"
        private const val KEY_PUSH_TOKEN_HASH = "push_token_hash"
        private const val KEY_SIGNIN_STATE = "signin_state"
        private const val KEY_SIGNIN_AT = "signin_started_at"
        private const val KEY_BADGE_TIP = "badge_tip_shown"
        private const val KEY_PUSH_OFFERED = "push_offered"
        private const val KEY_MAIL_SEEN_AT = "mail_seen_at"
    }
}
