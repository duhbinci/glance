package dev.duhbinci.glance

import android.app.Dialog
import android.app.NativeActivity
import android.content.Intent
import android.content.pm.ResolveInfo
import android.graphics.Color
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.widget.AdapterView
import android.widget.BaseAdapter
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.TextView

/** Hosts the Slint NativeActivity, hides system bars, and provides the Android app drawer. */
class GlanceActivity : NativeActivity() {
    private var drawer: Dialog? = null

    companion object {
        private var instance: GlanceActivity? = null

        @JvmStatic
        fun openAppDrawer() {
            instance?.runOnUiThread { instance?.showAppDrawer() }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        instance = this
        super.onCreate(savedInstanceState)
        hideSystemBars()
    }

    override fun onDestroy() {
        if (instance === this) {
            instance = null
        }
        drawer?.dismiss()
        super.onDestroy()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            hideSystemBars()
        }
    }

    @Suppress("DEPRECATION")
    override fun onBackPressed() {
        // A home app stays on Home when Back is pressed; dismiss the drawer if it is open.
        if (drawer?.isShowing == true) {
            drawer?.dismiss()
        }
    }

    private fun showAppDrawer() {
        if (drawer?.isShowing == true) {
            return
        }
        val pm = packageManager
        val launchIntent = Intent(Intent.ACTION_MAIN, null).addCategory(Intent.CATEGORY_LAUNCHER)
        val apps = pm.queryIntentActivities(launchIntent, 0)
            .filter { it.activityInfo.packageName != packageName }
            .sortedBy { it.loadLabel(pm).toString().lowercase() }
        val density = resources.displayMetrics.density
        val padH = (32 * density).toInt()
        val padV = (24 * density).toInt()

        val dialog = Dialog(this, android.R.style.Theme_Black_NoTitleBar_Fullscreen)
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Color.parseColor("#101418"))
            setPadding(padH, padV, padH, padV)
        }
        val title = TextView(this).apply {
            text = "All apps"
            setTextColor(Color.parseColor("#ffca85"))
            textSize = 22f
            setPadding(0, 0, 0, (16 * density).toInt())
        }
        root.addView(title)

        val list = ListView(this).apply {
            divider = null
            setBackgroundColor(Color.parseColor("#101418"))
            adapter = object : BaseAdapter() {
                override fun getCount(): Int = apps.size
                override fun getItem(position: Int): Any = apps[position]
                override fun getItemId(position: Int): Long = position.toLong()

                override fun getView(position: Int, convertView: View?, parent: ViewGroup?): View {
                    val row = (convertView as? LinearLayout) ?: LinearLayout(this@GlanceActivity).apply {
                        orientation = LinearLayout.HORIZONTAL
                        gravity = Gravity.CENTER_VERTICAL
                        setPadding(0, (10 * density).toInt(), 0, (10 * density).toInt())
                    }
                    row.removeAllViews()
                    val info: ResolveInfo = apps[position]
                    val icon = ImageView(this@GlanceActivity).apply {
                        setImageDrawable(info.loadIcon(pm))
                        layoutParams = LinearLayout.LayoutParams((56 * density).toInt(), (56 * density).toInt())
                    }
                    val label = TextView(this@GlanceActivity).apply {
                        text = info.loadLabel(pm)
                        setTextColor(Color.parseColor("#edecee"))
                        textSize = 20f
                        setPadding((20 * density).toInt(), 0, 0, 0)
                    }
                    row.addView(icon)
                    row.addView(label)
                    return row
                }
            }
            onItemClickListener = AdapterView.OnItemClickListener { _, _, position, _ ->
                val launch = pm.getLaunchIntentForPackage(apps[position].activityInfo.packageName)
                if (launch != null) {
                    launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
                    startActivity(launch)
                }
                drawer?.dismiss()
            }
        }
        root.addView(
            list,
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.MATCH_PARENT),
        )
        dialog.setContentView(root)
        dialog.window?.setLayout(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.MATCH_PARENT)
        dialog.setOnDismissListener {
            drawer = null
            hideSystemBars()
        }
        drawer = dialog
        dialog.show()
    }

    private fun hideSystemBars() {
        window.setFlags(
            WindowManager.LayoutParams.FLAG_FULLSCREEN,
            WindowManager.LayoutParams.FLAG_FULLSCREEN,
        )
        window.decorView.systemUiVisibility = (
            View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                or View.SYSTEM_UI_FLAG_FULLSCREEN
                or View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                or View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                or View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                or View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
            )
    }
}
