package dev.duhbinci.glance

import android.app.Activity
import android.content.Context
import android.graphics.drawable.GradientDrawable
import android.view.Gravity
import android.view.View
import android.view.inputmethod.InputMethodManager
import android.widget.TextView

internal val GlanceBackground: Int = 0xFF101418.toInt()
internal val GlancePanel: Int = 0xFF1C2530.toInt()
internal val GlanceText: Int = 0xFFEDECEE.toInt()
internal val GlanceSoft: Int = 0xFF9BA5B2.toInt()
internal val GlanceAccent: Int = 0xFFFFCA85.toInt()

internal fun Activity.dp(value: Int): Int = (value * resources.displayMetrics.density).toInt()

internal fun roundedBackground(
    activity: Activity,
    color: Int,
    radiusDp: Int,
): GradientDrawable = GradientDrawable().apply {
    setColor(color)
    cornerRadius = activity.dp(radiusDp).toFloat()
}

internal fun actionButton(
    activity: Activity,
    label: String,
    textColor: Int = GlanceText,
    background: Int = GlancePanel,
    textSize: Float = 16f,
): TextView = TextView(activity).apply {
    text = label
    setTextColor(textColor)
    this.textSize = textSize
    gravity = Gravity.CENTER
    isClickable = true
    isFocusable = true
    this.background = roundedBackground(activity, background, 10)
    setPadding(activity.dp(14), activity.dp(10), activity.dp(14), activity.dp(10))
    setMinHeight(activity.dp(48))
}

internal fun hideKeyboard(activity: Activity, view: View?) {
    val token = view?.windowToken ?: return
    val manager =
        activity.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager ?: return
    manager.hideSoftInputFromWindow(token, 0)
}
