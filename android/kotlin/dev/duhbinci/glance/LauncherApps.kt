package dev.duhbinci.glance

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.ResolveInfo
import android.graphics.drawable.Drawable
import android.net.Uri
import android.provider.Settings
import android.widget.Toast

internal data class AppEntry(
    val packageName: String,
    val activityName: String,
    val label: String,
    val icon: Drawable?,
)

internal object LauncherPrefs {
    private const val NAME = "glance_launcher"
    private const val KEY_FAVOURITES = "favourite_packages"
    private const val KEY_HIDDEN = "hidden_packages"

    private fun prefs(context: Context): SharedPreferences =
        context.getSharedPreferences(NAME, Context.MODE_PRIVATE)

    fun favourites(context: Context): MutableSet<String> =
        prefs(context).getStringSet(KEY_FAVOURITES, emptySet<String>())?.toMutableSet()
            ?: mutableSetOf()

    fun hidden(context: Context): MutableSet<String> =
        prefs(context).getStringSet(KEY_HIDDEN, emptySet<String>())?.toMutableSet()
            ?: mutableSetOf()

    fun saveFavourites(context: Context, packages: Set<String>) {
        prefs(context).edit().putStringSet(KEY_FAVOURITES, packages.toSet()).apply()
    }

    fun saveHidden(context: Context, packages: Set<String>) {
        prefs(context).edit().putStringSet(KEY_HIDDEN, packages.toSet()).apply()
    }
}

internal object LauncherApps {
    fun load(context: Context): List<AppEntry> {
        val pm = context.packageManager
        val intent = Intent(Intent.ACTION_MAIN, null).addCategory(Intent.CATEGORY_LAUNCHER)
        val resolved: List<ResolveInfo> = try {
            pm.queryIntentActivities(intent, 0)
        } catch (_: Exception) {
            emptyList()
        }
        val seen = HashSet<String>()
        val entries = ArrayList<AppEntry>()
        for (info in resolved) {
            val activityInfo = info.activityInfo ?: continue
            if (activityInfo.packageName == context.packageName) continue
            val component = "${activityInfo.packageName}/${activityInfo.name}"
            if (!seen.add(component)) continue
            val label = try {
                info.loadLabel(pm).toString()
            } catch (_: Exception) {
                ""
            }.ifBlank { activityInfo.packageName }
            val icon = try {
                info.loadIcon(pm)
            } catch (_: Exception) {
                null
            }
            entries.add(
                AppEntry(
                    packageName = activityInfo.packageName,
                    activityName = activityInfo.name,
                    label = label,
                    icon = icon,
                ),
            )
        }
        return entries.sortedBy { it.label.lowercase() }
    }

    fun launch(activity: Activity, entry: AppEntry): Boolean =
        launchComponent(activity, entry.packageName, entry.activityName, entry.label)

    fun launchComponent(
        activity: Activity,
        packageName: String,
        activityName: String,
        label: String = packageName,
    ): Boolean {
        val launch = Intent(Intent.ACTION_MAIN).apply {
            addCategory(Intent.CATEGORY_LAUNCHER)
            setClassName(packageName, activityName)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
        }
        if (tryStart(activity, launch)) return true
        val fallback = activity.packageManager.getLaunchIntentForPackage(packageName)
        if (fallback != null) {
            fallback.addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED,
            )
            if (tryStart(activity, fallback)) return true
        }
        Toast.makeText(activity, "Could not open $label", Toast.LENGTH_SHORT).show()
        return false
    }

    fun tryStart(activity: Activity, intent: Intent): Boolean = try {
        activity.startActivity(intent)
        true
    } catch (_: Exception) {
        false
    }

    fun openAppInfo(activity: Activity, entry: AppEntry) {
        val intent = Intent(
            Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
            Uri.fromParts("package", entry.packageName, null),
        ).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        if (!tryStart(activity, intent)) {
            Toast.makeText(activity, "App info is not available", Toast.LENGTH_SHORT).show()
        }
    }

    fun uninstall(activity: Activity, entry: AppEntry) {
        val intent = Intent(
            Intent.ACTION_DELETE,
            Uri.fromParts("package", entry.packageName, null),
        ).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        if (!tryStart(activity, intent)) {
            Toast.makeText(activity, "Uninstall is not available", Toast.LENGTH_SHORT).show()
        }
    }
}
