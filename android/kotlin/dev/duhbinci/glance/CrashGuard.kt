package dev.duhbinci.glance

import android.content.Context

/** Detects repeated launcher crashes and keeps the plain safe screen enabled until reset. */
internal object CrashGuard {
    private const val PREFS = "glance_recovery"
    private const val KEY_STARTS = "start_times"
    private const val KEY_SAFE_MODE = "safe_mode"
    private const val WINDOW_MS = 60_000L
    private const val CRASH_LIMIT = 3

    fun shouldEnterSafeMode(context: Context): Boolean {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        if (prefs.getBoolean(KEY_SAFE_MODE, false)) return true
        val now = System.currentTimeMillis()
        val recent = parseStarts(prefs.getString(KEY_STARTS, "").orEmpty())
            .filter { it <= now + 5_000L && now - it <= WINDOW_MS }
            .toMutableList()
        recent.add(now)
        val enterSafeMode = recent.size >= CRASH_LIMIT
        val editor = prefs.edit()
        if (enterSafeMode) {
            editor.putBoolean(KEY_SAFE_MODE, true)
            editor.remove(KEY_STARTS)
        } else {
            editor.putString(KEY_STARTS, recent.joinToString(","))
        }
        editor.commit()
        return enterSafeMode
    }

    fun reset(context: Context) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_SAFE_MODE, false)
            .remove(KEY_STARTS)
            .commit()
    }

    private fun parseStarts(raw: String): List<Long> =
        raw.split(',').mapNotNull { part -> part.trim().toLongOrNull() }
}
