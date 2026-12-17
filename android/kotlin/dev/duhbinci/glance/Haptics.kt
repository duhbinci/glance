package dev.duhbinci.glance

import android.os.Build
import android.view.HapticFeedbackConstants
import android.view.View

/**
 * Light haptic ticks for the World clock dial, played through the view so the phone's
 * touch feedback setting applies and no VIBRATE permission is needed.
 */
object Haptics {
    const val STEP = 0
    const val SELECT = 2

    fun perform(view: View, kind: Int) {
        val constant = when (kind) {
            STEP ->
                if (Build.VERSION.SDK_INT >= 34) HapticFeedbackConstants.SEGMENT_FREQUENT_TICK
                else HapticFeedbackConstants.CLOCK_TICK
            SELECT ->
                if (Build.VERSION.SDK_INT >= 23) HapticFeedbackConstants.CONTEXT_CLICK
                else HapticFeedbackConstants.VIRTUAL_KEY
            else -> return
        }
        view.performHapticFeedback(constant)
    }
}
