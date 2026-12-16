package dev.duhbinci.glance

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.CalendarContract
import android.provider.Settings
import org.json.JSONArray
import org.json.JSONObject
import java.util.Calendar as JavaCalendar
import java.util.Locale
import java.util.TimeZone

/**
 * Reads Android's CalendarContract and opens Android's own account screens for Glance.
 *
 * The Rust side receives a small JSON snapshot; formatting, merging and page rules live there.
 */
object CalendarBridge {
    private const val PREFS = "glance_calendar"
    private const val PREFS_KEY = "state"
    private const val PERMISSION_REQUEST = 4701
    private const val HOUR_MS = 60L * 60 * 1000
    private const val DAY_MS = 24L * HOUR_MS

    private data class CalendarRow(
        val id: Long,
        val accountId: String,
        val provider: String,
        val label: String,
        val detail: String,
        val name: String,
        val color: String,
        val hidden: Boolean,
    ) {
        fun toJson(): JSONObject = JSONObject().apply {
            put("id", id.toString())
            put("account_id", accountId)
            put("name", name)
            put("color", color)
            put("hidden", hidden)
            put("show_in_next_meeting", true)
        }
    }

    private data class EventMeta(
        val uid: String,
        val status: String,
        val originalId: Long,
    )

    private fun activity(): Activity? = GlanceActivity.current()

    @JvmStatic
    fun readSnapshot(): String {
        val root = JSONObject()
        val act = activity()
        if (act == null) {
            return emptySnapshot(root, "unsupported")
        }
        if (act.checkSelfPermission(Manifest.permission.READ_CALENDAR) != PackageManager.PERMISSION_GRANTED) {
            return emptySnapshot(root, "needed")
        }
        try {
            fillSnapshot(act, root)
        } catch (_: SecurityException) {
            emptySnapshot(root, "needed")
        } catch (_: Exception) {
            // A vendor provider can fail on a missing column or a broken account; keep the app usable.
            emptySnapshot(root, "granted")
        }
        return root.toString()
    }

    private fun emptySnapshot(root: JSONObject, permission: String): String {
        root.put("permission", permission)
        root.put("accounts", JSONArray())
        root.put("calendars", JSONArray())
        root.put("events", JSONArray())
        return root.toString()
    }

    private fun fillSnapshot(act: Activity, root: JSONObject) {
        val calendars = readCalendars(act)
        val accounts = JSONArray()
        val seen = HashSet<String>()
        val calendarRows = JSONArray()
        for (row in calendars.values) {
            if (seen.add(row.accountId)) {
                accounts.put(JSONObject().apply {
                    put("id", row.accountId)
                    put("provider", row.provider)
                    put("label", row.label)
                    put("detail", row.detail)
                    put("state", "connected")
                })
            }
            calendarRows.put(row.toJson())
        }
        root.put("permission", "granted")
        root.put("accounts", accounts)
        root.put("calendars", calendarRows)
        root.put("events", readInstances(act, calendars))
    }

    private fun readCalendars(act: Activity): LinkedHashMap<Long, CalendarRow> {
        val result = LinkedHashMap<Long, CalendarRow>()
        val projection = arrayOf(
            CalendarContract.Calendars._ID,
            CalendarContract.Calendars.ACCOUNT_NAME,
            CalendarContract.Calendars.ACCOUNT_TYPE,
            CalendarContract.Calendars.CALENDAR_DISPLAY_NAME,
            CalendarContract.Calendars.CALENDAR_COLOR,
            CalendarContract.Calendars.CALENDAR_ACCESS_LEVEL,
            CalendarContract.Calendars.VISIBLE,
        )
        act.contentResolver
            .query(CalendarContract.Calendars.CONTENT_URI, projection, null, null, null)
            ?.use { cursor ->
                while (cursor.moveToNext()) {
                    val id = cursor.getLong(0)
                    val accountName = cursor.getString(1) ?: ""
                    val accountType = cursor.getString(2) ?: ""
                    val displayName = cursor.getString(3) ?: "Calendar"
                    val colorInt = cursor.getInt(4)
                    val access = cursor.getInt(5)
                    if (access != CalendarContract.Calendars.CAL_ACCESS_NONE) {
                        val visible = cursor.getInt(6) != 0
                        val accountId = "phone:$accountType:$accountName"
                        val provider = providerFor(accountType)
                        val label = if (accountName.isBlank()) {
                            if (provider == "google") "Google" else "Phone account"
                        } else {
                            accountName
                        }
                        val color = String.format(Locale.US, "#%06X", colorInt and 0xFFFFFF)
                        result[id] = CalendarRow(
                            id = id,
                            accountId = accountId,
                            provider = provider,
                            label = label,
                            detail = accountType,
                            name = displayName,
                            color = color,
                            hidden = !visible,
                        )
                    }
                }
            }
        return result
    }

    private fun providerFor(accountType: String): String = when {
        accountType.contains("google", ignoreCase = true) -> "google"
        else -> "phone"
    }

    private class InstanceReader(
        private val act: Activity,
        private val calendars: Map<Long, CalendarRow>,
    ) {
        private val metaCache = HashMap<Long, EventMeta>()

        fun read(begin: Long, end: Long): JSONArray {
            val events = JSONArray()
            val projection = arrayOf(
                CalendarContract.Instances.EVENT_ID,
                CalendarContract.Instances.CALENDAR_ID,
                CalendarContract.Instances.TITLE,
                CalendarContract.Instances.BEGIN,
                CalendarContract.Instances.END,
                CalendarContract.Instances.ALL_DAY,
                CalendarContract.Instances.EVENT_LOCATION,
                CalendarContract.Instances.DESCRIPTION,
            )
            val uri = CalendarContract.Instances.CONTENT_URI.buildUpon()
                .appendPath(begin.toString())
                .appendPath(end.toString())
                .build()
            act.contentResolver.query(uri, projection, null, null, null)?.use { cursor ->
                while (cursor.moveToNext()) {
                    val eventId = cursor.getLong(0)
                    val calendarId = cursor.getLong(1)
                    val calendar = calendars[calendarId]
                    if (calendar != null) {
                        val title = cursor.getString(2) ?: ""
                        val rawBegin = cursor.getLong(3)
                        val rawEnd = cursor.getLong(4)
                        val allDay = cursor.getInt(5) != 0
                        val location = cursor.getString(6) ?: ""
                        val description = cursor.getString(7) ?: ""
                        val meta = metaFor(eventId)
                        val beginMs = if (allDay) allDayLocalMillis(rawBegin) else rawBegin
                        val endMs = if (allDay) allDayLocalMillis(rawEnd) else rawEnd
                        val startSeconds = Math.floorDiv(beginMs, 1000L)
                        val endSeconds = Math.floorDiv(endMs, 1000L)
                        if (endSeconds > startSeconds) {
                            events.put(JSONObject().apply {
                                put("uid", meta.uid)
                                put("account_id", calendar.accountId)
                                put("calendar_id", calendarId.toString())
                                put("title", title)
                                put("start", startSeconds)
                                put("end", endSeconds)
                                put("all_day", allDay)
                                put("location", location)
                                put("meeting_link", extractMeetingLink(description, location))
                                put("status", meta.status)
                            })
                        }
                    }
                }
            }
            return events
        }

        private fun metaFor(eventId: Long): EventMeta {
            metaCache[eventId]?.let { return it }
            val projection = arrayOf(
                CalendarContract.Events.UID_2445,
                CalendarContract.Events.STATUS,
                CalendarContract.Events.SELF_ATTENDEE_STATUS,
                CalendarContract.Events.ORIGINAL_ID,
            )
            var uid = ""
            var status = "confirmed"
            var originalId = 0L
            act.contentResolver
                .query(
                    CalendarContract.Events.CONTENT_URI,
                    projection,
                    "${CalendarContract.Events._ID}=?",
                    arrayOf(eventId.toString()),
                    null,
                )
                ?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        uid = cursor.getString(0) ?: ""
                        val eventStatus = if (cursor.isNull(1)) {
                            CalendarContract.Events.STATUS_CONFIRMED
                        } else {
                            cursor.getInt(1)
                        }
                        val selfStatus = if (cursor.isNull(2)) -1 else cursor.getInt(2)
                        originalId = if (cursor.isNull(3)) 0L else cursor.getLong(3)
                        status = statusName(eventStatus, selfStatus)
                    }
                }
            if (uid.isBlank()) {
                uid = if (originalId > 0L) {
                    val parent = metaCache[originalId]
                    if (parent != null && parent.uid.isNotBlank()) {
                        parent.uid
                    } else {
                        "event-$originalId"
                    }
                } else {
                    "event-$eventId"
                }
            }
            val meta = EventMeta(uid, status, originalId)
            metaCache[eventId] = meta
            return meta
        }

        private fun statusName(eventStatus: Int, selfStatus: Int): String = when {
            eventStatus == CalendarContract.Events.STATUS_CANCELED -> "cancelled"
            selfStatus == CalendarContract.Attendees.ATTENDEE_STATUS_DECLINED -> "declined"
            eventStatus == CalendarContract.Events.STATUS_TENTATIVE -> "tentative"
            else -> "confirmed"
        }
    }

    private fun readInstances(act: Activity, calendars: Map<Long, CalendarRow>): JSONArray {
        val now = System.currentTimeMillis()
        val begin = now - HOUR_MS * 30L
        val end = now + DAY_MS * 4L
        return InstanceReader(act, calendars).read(begin, end)
    }

    private fun allDayLocalMillis(millis: Long): Long {
        // CalendarContract stores all-day bounds at UTC midnight; use the same calendar date locally.
        val utc = JavaCalendar.getInstance(TimeZone.getTimeZone("UTC"), Locale.US)
        utc.timeInMillis = millis
        val local = JavaCalendar.getInstance()
        local.clear()
        local.set(
            utc.get(JavaCalendar.YEAR),
            utc.get(JavaCalendar.MONTH),
            utc.get(JavaCalendar.DAY_OF_MONTH),
            0,
            0,
            0,
        )
        return local.timeInMillis
    }

    private val urlPattern = Regex("""https?://[^\s<>"']+""", RegexOption.IGNORE_CASE)
    private val meetingHosts = listOf(
        "zoom.us",
        "meet.google.com",
        "teams.microsoft.com",
        "teams.live.com",
        "webex.com",
        "whereby.com",
        "meet.jit.si",
    )

    private fun extractMeetingLink(description: String, location: String): String {
        val text = listOf(description, location).filter { it.isNotBlank() }.joinToString(" ")
        if (text.isBlank()) {
            return ""
        }
        val links = urlPattern.findAll(text)
            .map { it.value.trimEnd('.', ',', ';', ')', ']', '}') }
            .filter { it.length > 8 }
            .toList()
        if (links.isEmpty()) {
            return ""
        }
        val known = links.firstOrNull { link ->
            val lower = link.lowercase()
            meetingHosts.any { lower.contains(it) }
        }
        return known ?: links.first()
    }

    @JvmStatic
    fun requestCalendarPermission() {
        val act = activity() ?: return
        if (act.checkSelfPermission(Manifest.permission.READ_CALENDAR) == PackageManager.PERMISSION_GRANTED) {
            return
        }
        act.requestPermissions(arrayOf(Manifest.permission.READ_CALENDAR), PERMISSION_REQUEST)
    }

    @JvmStatic
    fun openAddAccount(googleOnly: Boolean) {
        val act = activity() ?: return
        val add = Intent(Settings.ACTION_ADD_ACCOUNT).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            if (googleOnly) {
                putExtra(Settings.EXTRA_ACCOUNT_TYPES, arrayOf("com.google"))
            }
        }
        if (tryStart(act, add)) {
            return
        }
        val generic = Intent(Settings.ACTION_ADD_ACCOUNT).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        if (tryStart(act, generic)) {
            return
        }
        if (tryStart(
                act,
                Intent(Settings.ACTION_SYNC_SETTINGS).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                },
            )
        ) {
            return
        }
        tryStart(
            act,
            Intent(Settings.ACTION_SETTINGS).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            },
        )
    }

    @JvmStatic
    fun openUrl(url: String) {
        if (!url.startsWith("https://") && !url.startsWith("http://")) {
            return
        }
        val act = activity() ?: return
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        tryStart(act, intent)
    }

    @JvmStatic
    fun loadPrefs(): String {
        val act = activity() ?: return "{}"
        return act.getSharedPreferences(PREFS, Activity.MODE_PRIVATE).getString(PREFS_KEY, "{}") ?: "{}"
    }

    @JvmStatic
    fun savePrefs(json: String) {
        if (json.length > 65536) {
            return
        }
        val act = activity() ?: return
        act.getSharedPreferences(PREFS, Activity.MODE_PRIVATE)
            .edit()
            .putString(PREFS_KEY, json)
            .apply()
    }

    private fun tryStart(act: Activity, intent: Intent): Boolean = try {
        act.startActivity(intent)
        true
    } catch (_: ActivityNotFoundException) {
        false
    } catch (_: SecurityException) {
        false
    }
}
