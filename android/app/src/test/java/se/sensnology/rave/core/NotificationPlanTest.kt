package se.sensnology.rave.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import se.sensnology.rave.core.NotificationPlan.Kind

class NotificationPlanTest {
    private fun payload(kind: String?, tag: String = "rav-x", roomKey: String? = null, unread: Int? = null) =
        PushPayload(title = "t", body = "b", tag = tag, hash = "#/mail", kind = kind, start = null, location = null, unread = unread, roomKey = roomKey)

    @Test
    fun eachKindHasItsOwnChannelAndGroup() {
        assertEquals(Kind.MAIL, NotificationPlan.kindOf(payload(null)))
        assertEquals(Kind.CHAT, NotificationPlan.kindOf(payload("chat")))
        assertEquals(Kind.CALENDAR, NotificationPlan.kindOf(payload("reminder")))
        assertEquals(Kind.TASKS, NotificationPlan.kindOf(payload("task")))
        assertEquals(Kind.OTHER, NotificationPlan.kindOf(payload("test")))
        assertEquals(Kind.OTHER, NotificationPlan.kindOf(payload("notice")))
        assertEquals("chat", Kind.CHAT.channel)
        assertEquals("mail", Kind.MAIL.channel)
        assertEquals("calendar", Kind.CALENDAR.channel)
        assertEquals("tasks", Kind.TASKS.channel)
        // No two kinds share a group or a summary: the system never stacks them together.
        assertEquals(Kind.entries.size, Kind.entries.map { it.group }.toSet().size)
        assertEquals(Kind.entries.size, Kind.entries.map { it.summaryId }.toSet().size)
        assertEquals(Kind.CHAT, NotificationPlan.kindOfGroup(Kind.CHAT.group))
        assertNull(NotificationPlan.kindOfGroup(null))
    }

    @Test
    fun mailSharesOneNotificationAndChatHasOnePerRoom() {
        assertEquals(UnreadBadge.MAIL_TAG, NotificationPlan.tagFor(payload(null, tag = "rav-INBOX")))
        assertEquals(UnreadBadge.MAIL_TAG, NotificationPlan.tagFor(payload(null, tag = "rav-Work")))
        val a = NotificationPlan.tagFor(payload("chat", tag = "rav-chat-!a:x", roomKey = "0123456789"))
        val b = NotificationPlan.tagFor(payload("chat", tag = "rav-chat-!b:x", roomKey = "abcdef0123"))
        assertEquals("rave-chat-0123456789", a)
        assertTrue(a != b)
        assertFalse(a == UnreadBadge.MAIL_TAG)
        // Older servers send no key: the server's per-room tag.
        assertEquals("rav-chat-!a:x", NotificationPlan.tagFor(payload("chat", tag = "rav-chat-!a:x")))
        assertEquals("rav-cal-1", NotificationPlan.tagFor(payload("reminder", tag = "rav-cal-1")))
    }

    @Test
    fun onlyTheMailNotificationCarriesTheBadgeNumber() {
        assertEquals(12, NotificationPlan.numberFor(Kind.MAIL, 12))
        for (k in Kind.entries.filter { it != Kind.MAIL }) assertNull(k.name, NotificationPlan.numberFor(k, 12))
        // 0 or unknown: unset.
        assertNull(NotificationPlan.numberFor(Kind.MAIL, 0))
        assertNull(NotificationPlan.numberFor(Kind.MAIL, null))
    }

    @Test
    fun summariesStayWhileTheGroupHasChildren() {
        assertTrue(NotificationPlan.summaryNeeded(1))
        assertTrue(NotificationPlan.summaryNeeded(3))
        assertFalse(NotificationPlan.summaryNeeded(0))
    }

    @Test
    fun chatsReadElsewhereAreRemoved() {
        val showing = mapOf("rave-chat-aaaaaaaaaa" to "aaaaaaaaaa", "rave-chat-bbbbbbbbbb" to "bbbbbbbbbb", "rav-chat-!old" to null)
        // Room a still unread: b goes; one without a key (an older push) stays.
        assertEquals(listOf("rave-chat-bbbbbbbbbb"), NotificationPlan.chatToCancel(showing, 5, listOf("aaaaaaaaaa")))
        // Nothing unread: all go.
        assertEquals(showing.keys.toList(), NotificationPlan.chatToCancel(showing, 0, null))
        // The server did not say which rooms: none.
        assertEquals(emptyList<String>(), NotificationPlan.chatToCancel(showing, 5, null))
    }

    @Test
    fun aRoomsConversationKeepsItsLatestMessages() {
        var history = emptyList<String>()
        for (i in 1..3) history = ChatHistory.append(history, "m$i")
        assertEquals(listOf("m1", "m2", "m3"), history)
        for (i in 4..8) history = ChatHistory.append(history, "m$i")
        assertEquals(NotificationPlan.MAX_CHAT_MESSAGES, history.size)
        assertEquals(listOf("m4", "m5", "m6", "m7", "m8"), history)
        assertEquals(listOf("x"), ChatHistory.append(listOf("a"), "x", max = 0))
    }

    @Test
    fun theMailNotificationListsTheLatestMails() {
        // One mail: its title (sender – subject); several: the latest, in the body.
        assertEquals("Ann – Hi", MailLines.lineOf("Ann – Hi", "Inbox", 1))
        assertEquals("Bo – Re", MailLines.lineOf("3 new emails in Inbox", "Bo – Re", 3))
        assertEquals("Ann – Hi", MailLines.lineOf("Ann – Hi", "Inbox", null))
        var lines = MailLines.add(null, "a")
        lines = MailLines.add(lines, "b")
        assertEquals(listOf("b", "a"), lines)
        for (i in 1..10) lines = MailLines.add(lines, "n$i")
        assertEquals(NotificationPlan.MAX_MAIL_LINES, lines.size)
        assertEquals("n10", lines.first())
        // Nothing showing: afresh.
        assertEquals(listOf("c"), MailLines.add(null, "c"))
    }

    @Test
    fun onlySignedPushPicturePathsOnTheServerAreFetched() {
        val origin = Origin.of("https://mail.example.com")
        val path = "/api/push/img/u/1800000000/0123abcd/a/bQphbm5h"
        assertEquals("https://mail.example.com$path", PushPicture.url(origin, path))
        assertNull(PushPicture.url(origin, "https://evil.example/a.png"))
        assertNull(PushPicture.url(origin, "/api/messages/INBOX/1"))
        assertNull(PushPicture.url(origin, "/api/push/img/../../files/1"))
        assertNull(PushPicture.url(origin, "/api/push/img/a?b=c"))
        assertNull(PushPicture.url(null, path))
        assertNull(PushPicture.url(Origin.of("http://mail.example.com"), path))
    }

    @Test
    fun payloadsReadPicturesAndChatFields() {
        val p = PushPayload.parse(
            """{"title":"Anna in Family","body":"Look","tag":"rav-chat-!r","hash":"#/chat/r","kind":"chat",
               "avatar":"/api/push/img/u/1/s/a/x","image":"https://evil.example/x.png","sender":"Anna",
               "sender_key":"0123456789","room":"Family","room_key":"abcdef0123","group":true}""",
        )!!
        assertTrue(p.isChat)
        assertEquals("/api/push/img/u/1/s/a/x", p.avatar)
        assertNull("only signed paths", p.image)
        assertEquals("Anna", p.sender)
        assertEquals("0123456789", p.senderKey)
        assertEquals("Family", p.room)
        assertEquals("abcdef0123", p.roomKey)
        assertTrue(p.group)
        val b = PushPayload.parse("""{"kind":"badge","unread":3,"rooms":["abcdef0123","NOT A KEY"]}""")!!
        assertEquals(listOf("abcdef0123"), b.rooms)
        assertNull(PushPayload.parse("""{"kind":"badge","unread":3}""")!!.rooms)
    }
}
