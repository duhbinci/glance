package dev.duhbinci.glance

import android.app.Activity
import android.app.AlertDialog
import android.app.Dialog
import android.text.Editable
import android.text.InputType
import android.text.TextUtils
import android.text.TextWatcher
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.widget.AbsListView
import android.widget.BaseAdapter
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.TextView
import android.widget.Toast

/** Full-screen launcher app drawer with search, favourites, hidden apps and app actions. */
internal class AppDrawer(
    private val activity: Activity,
    private val onDismissed: () -> Unit,
) {
    private var dialog: Dialog? = null
    private var apps: List<AppEntry> = emptyList()
    private var shown: List<AppEntry> = emptyList()
    private var favourites: MutableSet<String> = mutableSetOf()
    private var hidden: MutableSet<String> = mutableSetOf()
    private var query: String = ""
    private var adapter: BaseAdapter? = null
    private var searchInput: EditText? = null
    private var hiddenButton: TextView? = null
    private var emptyView: TextView? = null

    val isShowing: Boolean get() = dialog?.isShowing == true

    @Suppress("DEPRECATION")
    fun show() {
        if (isShowing) return
        refreshData()
        val root = buildContent()
        val d = Dialog(activity, android.R.style.Theme_Black_NoTitleBar_Fullscreen)
        d.setContentView(root)
        d.setCancelable(true)
        d.setCanceledOnTouchOutside(false)
        d.window?.setLayout(
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.MATCH_PARENT,
        )
        d.window?.setSoftInputMode(
            WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE or
                WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN,
        )
        d.setOnKeyListener { _, keyCode, event ->
            if (keyCode == KeyEvent.KEYCODE_BACK) {
                if (event.action == KeyEvent.ACTION_UP) dismiss()
                true
            } else {
                false
            }
        }
        d.setOnShowListener {
            d.window?.let { SystemUi.hide(it) }
            searchInput?.clearFocus()
            root.requestFocus()
            hideKeyboard(activity, searchInput)
        }
        d.setOnDismissListener {
            if (dialog === d) dialog = null
            onDismissed()
        }
        dialog = d
        d.show()
        applyFilter()
    }

    fun refresh() {
        if (!isShowing) return
        refreshData()
        applyFilter()
    }

    fun dismiss() {
        hideKeyboard(activity, searchInput)
        val current = dialog
        dialog = null
        current?.dismiss()
    }

    private fun refreshData() {
        apps = LauncherApps.load(activity)
        favourites = LauncherPrefs.favourites(activity)
        hidden = LauncherPrefs.hidden(activity)
    }

    private fun buildContent(): LinearLayout {
        val root = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(GlanceBackground)
            setPadding(activity.dp(24), activity.dp(16), activity.dp(24), activity.dp(16))
            isFocusableInTouchMode = true
        }
        val header = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val title = TextView(activity).apply {
            text = "All apps"
            setTextColor(GlanceAccent)
            textSize = 22f
            setPadding(0, 0, activity.dp(14), 0)
        }
        val search = EditText(activity).apply {
            hint = "Search apps"
            setHintTextColor(GlanceSoft)
            setTextColor(GlanceText)
            textSize = 16f
            setSingleLine(true)
            inputType = InputType.TYPE_CLASS_TEXT
            setImeOptions(EditorInfo.IME_ACTION_SEARCH)
            background = roundedBackground(activity, GlancePanel, 10)
            setPadding(activity.dp(14), activity.dp(8), activity.dp(14), activity.dp(8))
            setMinHeight(activity.dp(44))
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(
                    s: CharSequence?,
                    start: Int,
                    count: Int,
                    after: Int,
                ) = Unit

                override fun onTextChanged(
                    s: CharSequence?,
                    start: Int,
                    before: Int,
                    count: Int,
                ) {
                    query = s?.toString().orEmpty()
                    applyFilter()
                }

                override fun afterTextChanged(s: Editable?) = Unit
            })
            setOnEditorActionListener { view, actionId, event ->
                if (actionId == EditorInfo.IME_ACTION_SEARCH ||
                    (event?.keyCode == KeyEvent.KEYCODE_ENTER &&
                        event.action == KeyEvent.ACTION_DOWN)
                ) {
                    clearFocus()
                    hideKeyboard(activity, view)
                    true
                } else {
                    false
                }
            }
        }
        searchInput = search
        header.addView(title)
        header.addView(
            search,
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f),
        )
        val hiddenAction = actionButton(activity, "Hidden", textSize = 14f).apply {
            visibility = View.GONE
            setOnClickListener { showHiddenDialog() }
        }
        hiddenButton = hiddenAction
        header.addView(
            hiddenAction,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { marginStart = activity.dp(8) },
        )

        val listAdapter = object : BaseAdapter() {
            override fun getCount(): Int = shown.size
            override fun getItem(position: Int): Any? = shown.getOrNull(position)
            override fun getItemId(position: Int): Long = position.toLong()

            override fun getView(position: Int, convertView: View?, parent: ViewGroup?): View {
                val row: LinearLayout
                val holder: RowHolder
                if (convertView is LinearLayout && convertView.tag is RowHolder) {
                    row = convertView
                    holder = convertView.tag as RowHolder
                } else {
                    row = LinearLayout(activity).apply {
                        orientation = LinearLayout.HORIZONTAL
                        gravity = Gravity.CENTER_VERTICAL
                        setPadding(0, activity.dp(5), 0, activity.dp(5))
                        layoutParams = AbsListView.LayoutParams(
                            ViewGroup.LayoutParams.MATCH_PARENT,
                            ViewGroup.LayoutParams.WRAP_CONTENT,
                        )
                        descendantFocusability = ViewGroup.FOCUS_BLOCK_DESCENDANTS
                    }
                    val icon = ImageView(activity).apply {
                        layoutParams = LinearLayout.LayoutParams(activity.dp(44), activity.dp(44))
                        scaleType = ImageView.ScaleType.FIT_CENTER
                    }
                    val label = TextView(activity).apply {
                        layoutParams = LinearLayout.LayoutParams(
                            0,
                            ViewGroup.LayoutParams.WRAP_CONTENT,
                            1f,
                        )
                        setTextColor(GlanceText)
                        textSize = 18f
                        maxLines = 1
                        ellipsize = TextUtils.TruncateAt.END
                        setPadding(activity.dp(16), 0, activity.dp(8), 0)
                    }
                    val star = TextView(activity).apply {
                        layoutParams = LinearLayout.LayoutParams(
                            ViewGroup.LayoutParams.WRAP_CONTENT,
                            ViewGroup.LayoutParams.WRAP_CONTENT,
                        )
                        setTextColor(GlanceAccent)
                        textSize = 20f
                        gravity = Gravity.CENTER
                        setPadding(activity.dp(8), 0, activity.dp(4), 0)
                    }
                    row.addView(icon)
                    row.addView(label)
                    row.addView(star)
                    holder = RowHolder(icon, label, star)
                    row.tag = holder
                }
                val entry = shown[position]
                holder.icon.setImageDrawable(entry.icon)
                holder.label.text = entry.label
                val favourite = entry.packageName in favourites
                holder.star.text = if (favourite) "★" else ""
                holder.star.contentDescription = if (favourite) "Favourite" else null
                return row
            }
        }
        adapter = listAdapter
        val list = ListView(activity).apply {
            divider = null
            setBackgroundColor(GlanceBackground)
            this.adapter = listAdapter
            setOnItemClickListener { _, _, position, _ ->
                val entry = shown.getOrNull(position) ?: return@setOnItemClickListener
                dismiss()
                LauncherApps.launch(activity, entry)
            }
            setOnItemLongClickListener { _, _, position, _ ->
                val entry = shown.getOrNull(position) ?: return@setOnItemLongClickListener false
                showOptions(entry)
                true
            }
        }
        val empty = TextView(activity).apply {
            gravity = Gravity.CENTER
            setTextColor(GlanceSoft)
            textSize = 16f
            setPadding(0, activity.dp(32), 0, 0)
        }
        emptyView = empty
        root.addView(
            header,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ),
        )
        root.addView(
            list,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f).apply {
                topMargin = activity.dp(8)
            },
        )
        root.addView(
            empty,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f).apply {
                topMargin = activity.dp(8)
            },
        )
        list.emptyView = empty
        return root
    }

    private fun applyFilter() {
        val needle = query.trim().lowercase()
        shown = apps.asSequence()
            .filter { it.packageName !in hidden }
            .filter {
                needle.isEmpty() ||
                    it.label.lowercase().contains(needle) ||
                    it.packageName.lowercase().contains(needle)
            }
            .sortedWith(
                compareBy<AppEntry> { it.packageName !in favourites }
                    .thenBy { it.label.lowercase() },
            )
            .toList()
        adapter?.notifyDataSetChanged()
        val installedHidden = hidden.count { pkg -> apps.any { it.packageName == pkg } }
        hiddenButton?.visibility = if (installedHidden == 0) View.GONE else View.VISIBLE
        hiddenButton?.text = "Hidden ($installedHidden)"
        emptyView?.text =
            if (needle.isEmpty()) "No apps found" else "No apps match \"${query.trim()}\""
    }

    private fun showOptions(entry: AppEntry) {
        val isFavourite = entry.packageName in favourites
        val labels = arrayOf(
            if (isFavourite) "Remove from favourites" else "Add to favourites",
            "Hide app",
            "App info",
            "Uninstall",
        )
        AlertDialog.Builder(activity, android.R.style.Theme_DeviceDefault_Dialog_Alert)
            .setTitle(entry.label)
            .setItems(labels) { _, which ->
                when (which) {
                    0 -> {
                        if (isFavourite) {
                            favourites.remove(entry.packageName)
                        } else {
                            favourites.add(entry.packageName)
                        }
                        LauncherPrefs.saveFavourites(activity, favourites)
                        applyFilter()
                    }
                    1 -> {
                        hidden.add(entry.packageName)
                        LauncherPrefs.saveHidden(activity, hidden)
                        applyFilter()
                        Toast.makeText(
                            activity,
                            "Hidden ${entry.label}",
                            Toast.LENGTH_SHORT,
                        ).show()
                    }
                    2 -> {
                        dismiss()
                        LauncherApps.openAppInfo(activity, entry)
                    }
                    3 -> {
                        dismiss()
                        LauncherApps.uninstall(activity, entry)
                    }
                }
            }
            .setNegativeButton("Cancel", null)
            .show()
    }

    private fun showHiddenDialog() {
        val hiddenApps = apps.filter { it.packageName in hidden }.distinctBy { it.packageName }
        if (hiddenApps.isEmpty()) return
        val labels = hiddenApps.map { it.label }.toTypedArray()
        AlertDialog.Builder(activity, android.R.style.Theme_DeviceDefault_Dialog_Alert)
            .setTitle("Hidden apps")
            .setItems(labels) { _, which ->
                val entry = hiddenApps[which]
                hidden.remove(entry.packageName)
                LauncherPrefs.saveHidden(activity, hidden)
                applyFilter()
                Toast.makeText(activity, "Shown ${entry.label}", Toast.LENGTH_SHORT).show()
            }
            .setNegativeButton("Close", null)
            .show()
    }

    private class RowHolder(
        val icon: ImageView,
        val label: TextView,
        val star: TextView,
    )
}
