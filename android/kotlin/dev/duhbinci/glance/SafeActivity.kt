package dev.duhbinci.glance

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.provider.Settings
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast

/** Plain Android recovery screen shown after repeated launcher crashes. */
class SafeActivity : Activity() {
    private var appDrawer: AppDrawer? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(buildContent())
        SystemUi.configure(window)
    }

    override fun onResume() {
        super.onResume()
        SystemUi.hide(window)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) SystemUi.hide(window)
    }

    override fun onDestroy() {
        appDrawer?.dismiss()
        appDrawer = null
        super.onDestroy()
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.keyCode == KeyEvent.KEYCODE_BACK) {
            if (event.action == KeyEvent.ACTION_UP && appDrawer?.isShowing == true) {
                appDrawer?.dismiss()
            }
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
    override fun onBackPressed() {
        if (appDrawer?.isShowing == true) appDrawer?.dismiss()
    }

    private fun buildContent(): LinearLayout {
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(GlanceBackground)
            setPadding(dp(32), dp(24), dp(32), dp(24))
            gravity = Gravity.CENTER_VERTICAL
        }
        val title = TextView(this).apply {
            text = "Glance safe mode"
            setTextColor(GlanceAccent)
            textSize = 26f
            setTypeface(typeface, android.graphics.Typeface.BOLD)
        }
        val message = TextView(this).apply {
            text = "Glance closed three times within a minute. Open the app list, Settings, or use the old launcher."
            setTextColor(GlanceText)
            textSize = 16f
            setPadding(0, dp(10), 0, dp(18))
        }
        root.addView(title)
        root.addView(message)

        val primaryRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val appsButton = actionButton(this, "All apps").apply {
            setOnClickListener { showAppList() }
        }
        val settingsButton = actionButton(this, "Settings").apply {
            setOnClickListener { openSettings() }
        }
        val oldLauncherButton = actionButton(this, "Use the old launcher").apply {
            setOnClickListener { openHomeSettings() }
        }
        addWeighted(primaryRow, appsButton, 1f)
        addWeighted(primaryRow, settingsButton, 1f)
        addWeighted(primaryRow, oldLauncherButton, 1.2f)
        root.addView(
            primaryRow,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ),
        )

        val retryButton = actionButton(this, "Try Glance again", textColor = GlanceAccent).apply {
            setOnClickListener { retryGlance() }
        }
        root.addView(
            retryButton,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(10) },
        )
        return root
    }

    private fun addWeighted(row: LinearLayout, view: View, weight: Float) {
        val params = LinearLayout.LayoutParams(
            0,
            ViewGroup.LayoutParams.WRAP_CONTENT,
            weight,
        )
        if (row.childCount > 0) params.marginStart = dp(8)
        row.addView(view, params)
    }

    private fun showAppList() {
        if (appDrawer?.isShowing == true) return
        val drawer = AppDrawer(this) { appDrawer = null }
        appDrawer = drawer
        drawer.show()
    }

    private fun openSettings() {
        val intent = Intent(Settings.ACTION_SETTINGS).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        if (!LauncherApps.tryStart(this, intent)) {
            Toast.makeText(this, "Settings is not available", Toast.LENGTH_SHORT).show()
        }
    }

    private fun openHomeSettings() {
        val homeSettings = Intent(Settings.ACTION_HOME_SETTINGS).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        if (LauncherApps.tryStart(this, homeSettings)) return
        val settings = Intent(Settings.ACTION_SETTINGS).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        if (!LauncherApps.tryStart(this, settings)) {
            Toast.makeText(this, "Home settings are not available", Toast.LENGTH_SHORT).show()
        }
    }

    private fun retryGlance() {
        CrashGuard.reset(this)
        val intent = Intent(this, GlanceActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
        }
        if (LauncherApps.tryStart(this, intent)) {
            finish()
        } else {
            Toast.makeText(this, "Could not start Glance", Toast.LENGTH_SHORT).show()
        }
    }
}
