package se.sensnology.rave.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import se.sensnology.rave.core.UnreadBadge.Action

class UnreadBadgeTest {
    @Test
    fun countsChangeTheMailNotification() {
        // 0 removes the notification (the badge goes), shown or not.
        assertEquals(Action.Cancel, UnreadBadge.plan(0, showing = true, current = 3))
        assertEquals(Action.Cancel, UnreadBadge.plan(0, showing = false, current = 0))
        // A new count renumbers the one showing.
        assertEquals(Action.Renumber(2), UnreadBadge.plan(2, showing = true, current = 3))
        // Nothing showing: no new notification just for a badge.
        assertEquals(Action.None, UnreadBadge.plan(5, showing = false, current = 0))
        // The same count, or none known: nothing.
        assertEquals(Action.None, UnreadBadge.plan(3, showing = true, current = 3))
        assertEquals(Action.None, UnreadBadge.plan(null, showing = true, current = 3))
        assertEquals(Action.None, UnreadBadge.plan(-1, showing = true, current = 3))
    }

    @Test
    fun mailNotificationSaysTheNewMessagesNotTheUnread() {
        // Nothing showing: the push alone, as the server worded it.
        val first = UnreadBadge.mailText(previous = null, count = null, title = "Ann – Hi", body = "Inbox")
        assertEquals(UnreadBadge.MailText(false, 1, "Inbox", "Inbox"), first)
        assertEquals(3, UnreadBadge.mailText(null, 3, "3 new emails in Inbox", "Bo – Re").newCount)
        // Onto the one showing: its new messages plus the push's, with the latest as the text.
        val second = UnreadBadge.mailText(previous = 1, count = 1, title = "Bo – Lunch", body = "Inbox")
        assertEquals(UnreadBadge.MailText(true, 2, "Bo – Lunch", "Bo – Lunch\nInbox"), second)
        assertEquals(5, UnreadBadge.mailText(2, 3, "3 new emails in Inbox", "Cy – S").newCount)
        // A chat message (no count) is one more; a nonsense count too.
        assertEquals(3, UnreadBadge.mailText(2, null, "Bo in Family", "Hej").newCount)
        assertEquals(3, UnreadBadge.mailText(2, 0, "x", "y").newCount)
        // An empty title leaves the body as the text; the count stops growing somewhere.
        assertEquals("Inbox", UnreadBadge.mailText(1, 1, "", "Inbox").text)
        assertEquals(UnreadBadge.MAX_NEW, UnreadBadge.mailText(UnreadBadge.MAX_NEW, 5, "x", "y").newCount)
    }

    @Test
    fun newMessagesCountFromWhenTheAppWasLastOpen() {
        // Showing and posted after the app was last in front: its count goes on.
        assertEquals(4, UnreadBadge.previousNew(showing = true, stored = 4, postedAt = 2000, seenAt = 1000))
        // App versions that kept no count: the notification stood for one.
        assertEquals(1, UnreadBadge.previousNew(showing = true, stored = null, postedAt = 2000, seenAt = 1000))
        // Seen in the app since, or nothing showing (cleared, opened): counted afresh.
        assertNull(UnreadBadge.previousNew(showing = true, stored = 4, postedAt = 1000, seenAt = 1500))
        assertNull(UnreadBadge.previousNew(showing = false, stored = null, postedAt = 0, seenAt = 0))
    }

    @Test
    fun countsAreSane() {
        assertEquals(4, UnreadBadge.sane(4))
        assertEquals(4, UnreadBadge.sane(4L))
        assertEquals(4, UnreadBadge.sane(4.0))
        assertEquals(0, UnreadBadge.sane(0))
        assertNull(UnreadBadge.sane(-1))
        assertNull(UnreadBadge.sane(4.5))
        assertNull(UnreadBadge.sane("4"))
        assertNull(UnreadBadge.sane(null))
        assertNull(UnreadBadge.sane(Long.MAX_VALUE))
    }

    @Test
    fun badgeTipOnlyWhereTheSettingIsOffByDefault() {
        listOf("OnePlus", "OPPO", "realme", " oneplus ").forEach { assertTrue(it, UnreadBadge.needsBadgeSettingTip(it)) }
        listOf("Google", "samsung", "Xiaomi", "", null).forEach { assertFalse("$it", UnreadBadge.needsBadgeSettingTip(it)) }
    }

    @Test
    fun payloadsCarryTheCount() {
        val mail = PushPayload.parse("""{"title":"Ann – Hi","body":"Inbox","tag":"rav-INBOX","hash":"#/mail/INBOX/1","unread":7}""")!!
        assertEquals(7, mail.unread)
        assertNull(mail.count)
        assertEquals(3, PushPayload.parse("""{"title":"3 new emails in Inbox","body":"","tag":"t","hash":"","count":3,"unread":347}""")!!.count)
        assertFalse(mail.isBadge)
        val badge = PushPayload.parse("""{"title":"","body":"","tag":"rav-badge","hash":"#/mail/INBOX","kind":"badge","unread":0}""")!!
        assertTrue(badge.isBadge)
        assertEquals(0, badge.unread)
        // Older servers send none; nonsense is ignored.
        assertNull(PushPayload.parse("""{"title":"x","body":"","tag":"t","hash":""}""")!!.unread)
        assertNull(PushPayload.parse("""{"title":"x","body":"","tag":"t","hash":"","unread":"3"}""")!!.unread)
    }

    @Test
    fun pageSendsTheCount() {
        assertEquals(PageMessage.Unread(12), BridgeProtocol.parse("""{"type":"unread","count":12}"""))
        assertEquals(PageMessage.Unread(0), BridgeProtocol.parse("""{"type":"unread","count":0}"""))
        assertNull(BridgeProtocol.parse("""{"type":"unread"}"""))
        assertNull(BridgeProtocol.parse("""{"type":"unread","count":-2}"""))
        assertNull(BridgeProtocol.parse("""{"type":"unread","count":"12"}"""))
    }
}
