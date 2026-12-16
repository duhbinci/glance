package dev.duhbinci.glance

import android.app.NativeActivity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.content.pm.Signature
import android.content.res.Configuration
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.net.Uri
import android.os.BatteryManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.view.KeyEvent
import android.view.WindowManager
import android.widget.Toast
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

/** Hosts the Slint NativeActivity, keeps it as a home app, and provides the Android app drawer. */
class GlanceActivity : NativeActivity() {
    private var drawer: AppDrawer? = null
    private var batteryReceiver: BroadcastReceiver? = null
    private var nextPermissionRequestCode = 0x1000
    private val pendingPermissions = mutableMapOf<Int, Int>()
    private val activeLocationRequests = mutableSetOf<Int>()
    private var installReceiverRegistered = false
    private val installReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            if (intent == null) return
            val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
            when (status) {
                PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                    val confirm = Intent.EXTRA_INTENT.let { key ->
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                            intent.getParcelableExtra(key, Intent::class.java)
                        } else {
                            @Suppress("DEPRECATION")
                            intent.getParcelableExtra(key)
                        }
                    }
                    if (confirm != null) {
                        confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        startActivity(confirm)
                    }
                }
                PackageInstaller.STATUS_SUCCESS -> Unit
                else -> {
                    val message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
                        ?: "Android installer failed"
                    Toast.makeText(this@GlanceActivity, "Update failed: $message", Toast.LENGTH_LONG).show()
                }
            }
        }
    }

    companion object {
        private const val INSTALL_ACTION = "dev.duhbinci.glance.INSTALL_STATUS"
        private const val MAX_MANIFEST_BYTES = 256 * 1024
        private const val MAX_APK_BYTES = 256L * 1024L * 1024L
        private var instance: GlanceActivity? = null

        /** Current host activity for Kotlin platform bridges. */
        @JvmStatic
        fun current(): GlanceActivity? = instance

        @JvmStatic
        fun openAppDrawer() {
            instance?.runOnUiThread {
                val activity = instance ?: return@runOnUiThread
                if (!activity.isFinishing && !activity.isDestroyed) {
                    activity.showAppDrawer()
                }
            }
        }

        /** Opens the browser for a calendar sign-in URL. */
        @JvmStatic
        fun openSignIn(urlText: String): Boolean {
            val activity = instance ?: return false
            if (activity.isFinishing || activity.isDestroyed) return false
            return try {
                val intent = Intent(Intent.ACTION_VIEW, Uri.parse(urlText)).apply {
                    addCategory(Intent.CATEGORY_BROWSABLE)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
                activity.startActivity(intent)
                true
            } catch (_: Exception) {
                false
            }
        }

        /** Opens a launcher activity from the Slint bridge. */
        @JvmStatic
        fun launchApp(packageName: String, activityName: String) {
            instance?.runOnUiThread {
                val activity = instance ?: return@runOnUiThread
                if (activity.isFinishing || activity.isDestroyed) return@runOnUiThread
                activity.closeDrawer()
                LauncherApps.launchComponent(activity, packageName, activityName)
            }
        }

        /** Private app files directory for saved places, weather cache and the Focus timer. */
        @JvmStatic
        fun dataDir(): String? = instance?.filesDir?.absolutePath

        /** Private cache directory for temporary update manifests and APKs. */
        @JvmStatic
        fun cacheDirPath(): String = instance?.cacheDir?.absolutePath ?: ""

        /** Primary Android ABI of this build. */
        @JvmStatic
        fun supportedAbi(): String = Build.SUPPORTED_ABIS.firstOrNull() ?: ""

        /** Fetches a release manifest over HTTPS into a local path; empty result means success. */
        @JvmStatic
        fun fetchUpdateManifest(urlText: String, destPath: String): String =
            downloadToFile(urlText, destPath, MAX_MANIFEST_BYTES.toLong(), false)

        /** Downloads an APK over HTTPS into a local path; empty result means success. */
        @JvmStatic
        fun downloadUpdateArtifact(urlText: String, destPath: String): String =
            downloadToFile(urlText, destPath, MAX_APK_BYTES, true)

        /** Checks the APK package and signer, then opens Android's package installer. */
        @JvmStatic
        fun installUpdateApk(path: String): String {
            val activity = instance ?: return "Glance is not running"
            val file = File(path)
            if (!file.isFile) return "Update file is missing"
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
                !activity.packageManager.canRequestPackageInstalls()
            ) {
                activity.runOnUiThread {
                    val intent = Intent(
                        Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                        Uri.parse("package:${activity.packageName}"),
                    ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    activity.startActivity(intent)
                }
                return "Allow Glance to install unknown apps, then tap Install again"
            }
            val signerError = verifyUpdateSigner(activity, file)
            if (signerError != null) return signerError
            return try {
                val installer = activity.packageManager.packageInstaller
                val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
                params.setSize(file.length())
                val sessionId = installer.createSession(params)
                val session = installer.openSession(sessionId)
                try {
                    session.openWrite("glance-update.apk", 0, file.length()).use { output ->
                        file.inputStream().use { input -> input.copyTo(output) }
                        session.fsync(output)
                    }
                    val intent = Intent(INSTALL_ACTION).setPackage(activity.packageName)
                    val pending = PendingIntent.getBroadcast(
                        activity,
                        sessionId,
                        intent,
                        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE,
                    )
                    session.commit(pending.intentSender)
                } catch (error: Exception) {
                    session.abandon()
                    throw error
                } finally {
                    session.close()
                }
                ""
            } catch (error: Exception) {
                error.message ?: "Could not open Android installer"
            }
        }

        private fun downloadToFile(
            urlText: String,
            destPath: String,
            maxBytes: Long,
            replaceAtomically: Boolean,
        ): String {
            return try {
                val url = URL(urlText)
                if (!url.protocol.equals("https", ignoreCase = true)) {
                    throw IOException("Update URL must use HTTPS")
                }
                val connection = (url.openConnection() as HttpURLConnection).apply {
                    connectTimeout = 15_000
                    readTimeout = 20_000
                    requestMethod = "GET"
                    instanceFollowRedirects = true
                    setRequestProperty("Accept", "application/json, application/vnd.android.package-archive, */*")
                }
                try {
                    val code = connection.responseCode
                    if (code !in 200..299) throw IOException("HTTP $code")
                    val expected = connection.contentLengthLong
                    if (expected > maxBytes) throw IOException("Downloaded file is too large")
                    val dest = File(destPath)
                    dest.parentFile?.mkdirs()
                    val target = if (replaceAtomically) File(destPath + ".part") else dest
                    var total = 0L
                    connection.inputStream.use { input ->
                        FileOutputStream(target).use { output ->
                            val buffer = ByteArray(64 * 1024)
                            while (true) {
                                val read = input.read(buffer)
                                if (read < 0) break
                                total += read
                                if (total > maxBytes) throw IOException("Downloaded file is too large")
                                output.write(buffer, 0, read)
                            }
                            output.fd.sync()
                        }
                    }
                    if (replaceAtomically) {
                        if (dest.exists() && !dest.delete()) throw IOException("Could not replace old download")
                        if (!target.renameTo(dest)) {
                            target.delete()
                            throw IOException("Could not finish download")
                        }
                    }
                    ""
                } finally {
                    connection.disconnect()
                }
            } catch (error: Exception) {
                if (replaceAtomically) File(destPath + ".part").delete()
                error.message ?: "Download failed"
            }
        }

        @Suppress("DEPRECATION")
        private fun signingFlags(): Int =
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                PackageManager.GET_SIGNING_CERTIFICATES
            } else {
                PackageManager.GET_SIGNATURES
            }

        private fun signerDigests(pm: PackageManager, info: PackageInfo): Set<String> {
            val signatures: Array<Signature>? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                info.signingInfo?.apkContentsSigners
            } else {
                @Suppress("DEPRECATION")
                info.signatures
            }
            if (signatures == null || signatures.isEmpty()) return emptySet()
            return signatures.map { signature -> sha256Hex(signature.toByteArray()) }.toSet()
        }

        private fun verifyUpdateSigner(activity: GlanceActivity, file: File): String? {
            return try {
                val pm = activity.packageManager
                val flags = signingFlags()
                val archive = pm.getPackageArchiveInfo(file.absolutePath, flags)
                    ?: return "Update file is not an Android APK"
                if (archive.packageName != activity.packageName) {
                    return "Update file is for a different app"
                }
                val current = signerDigests(pm, pm.getPackageInfo(activity.packageName, flags))
                val update = signerDigests(pm, archive)
                if (current.isEmpty() || update.isEmpty()) return "Could not verify update signature"
                if (current != update) return "Update file is signed with a different key"
                null
            } catch (error: Exception) {
                error.message ?: "Could not verify update signature"
            }
        }

        private fun sha256Hex(bytes: ByteArray): String {
            val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
            val hex = "0123456789abcdef"
            val out = StringBuilder(digest.size * 2)
            for (byte in digest) {
                val value = byte.toInt() and 0xff
                out.append(hex[value ushr 4])
                out.append(hex[value and 0x0f])
            }
            return out.toString()
        }

        /** Starts one runtime permission request group (comma separated); the answer returns to Rust by id. */
        @JvmStatic
        fun requestPermission(permissionGroup: String, requestId: Int): Boolean {
            val activity = instance ?: return false
            if (activity.isFinishing || activity.isDestroyed) {
                return false
            }
            activity.runOnUiThread {
                activity.requestPermissionOnUiThread(permissionGroup, requestId)
            }
            return true
        }

        /** Returns whether a manifest permission is currently granted. */
        @JvmStatic
        fun hasPermission(permission: String): Boolean {
            val activity = instance ?: return false
            return activity.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED
        }

        /** Android API level for version-specific permission behavior. */
        @JvmStatic
        fun sdkInt(): Int = Build.VERSION.SDK_INT

        /** Requests one location fix with the app's current location permission. */
        @JvmStatic
        fun requestLocation(requestId: Int): Boolean {
            val activity = instance ?: return false
            if (activity.isFinishing || activity.isDestroyed) {
                return false
            }
            activity.runOnUiThread {
                activity.requestLocationOnUiThread(requestId)
            }
            return true
        }

        /** Opens this app's Android settings page for changing refused permissions. */
        @JvmStatic
        fun openAppSettings(): Boolean {
            val activity = instance ?: return false
            val intent = Intent(
                Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                Uri.parse("package:" + activity.packageName),
            ).apply { addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) }
            return try {
                LauncherApps.tryStart(activity, intent)
            } catch (_: Exception) {
                false
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        if (CrashGuard.shouldEnterSafeMode(this)) {
            startActivity(Intent(this, SafeActivity::class.java))
            finish()
            return
        }
        instance = this
        super.onCreate(savedInstanceState)
        GlancePairing.attach(this)
        val filter = IntentFilter(INSTALL_ACTION)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            registerReceiver(installReceiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            registerReceiver(installReceiver, filter)
        }
        installReceiverRegistered = true
        SystemUi.configure(window)
        handleOAuthRedirect(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        if (isHomeIntent(intent)) {
            closeDrawer()
        }
        handleOAuthRedirect(intent)
    }

    private fun handleOAuthRedirect(intent: Intent?) {
        val data = intent?.data ?: return
        if (data.scheme == "glance" && data.host == "oauth") {
            try {
                nativeOnOAuthRedirect(data.toString())
            } catch (_: Throwable) {
                // The Rust side may not be loaded yet; the redirect can be retried manually.
            }
        }
    }

    override fun onResume() {
        super.onResume()
        SystemUi.hide(window)
        registerBatteryReceiver()
        drawer?.refresh()
    }

    override fun onPause() {
        unregisterBatteryReceiver()
        super.onPause()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        SystemUi.hide(window)
    }

    override fun onDestroy() {
        closeDrawer()
        unregisterBatteryReceiver()
        if (installReceiverRegistered) {
            try {
                unregisterReceiver(installReceiver)
            } catch (_: IllegalArgumentException) {
                // The receiver was already removed by the framework.
            }
            installReceiverRegistered = false
        }
        val unfinished = pendingPermissions.values.toList()
        pendingPermissions.clear()
        for (requestId in unfinished) {
            nativeOnPermissionResult(requestId, false)
        }
        val unfinishedLocations = activeLocationRequests.toList()
        activeLocationRequests.clear()
        for (requestId in unfinishedLocations) {
            nativeOnLocationResult(requestId, false, 0.0, 0.0, "Activity closed")
        }
        GlancePairing.detach(this)
        if (instance === this) {
            instance = null
        }
        super.onDestroy()
    }

    private external fun nativeOnOAuthRedirect(url: String)

    private external fun nativeOnPermissionResult(requestId: Int, granted: Boolean)

    private external fun nativeOnLocationResult(
        requestId: Int,
        ok: Boolean,
        latitude: Double,
        longitude: Double,
        error: String,
    )

    private fun requestPermissionOnUiThread(permissionGroup: String, requestId: Int) {
        val requested = permissionGroup
            .split(',')
            .map { it.trim() }
            .filter { it.isNotEmpty() }
        val missing = requested.filter {
            checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED
        }
        if (missing.isEmpty()) {
            nativeOnPermissionResult(requestId, true)
            return
        }
        val requestCode = nextPermissionRequestCode++
        pendingPermissions[requestCode] = requestId
        requestPermissions(missing.toTypedArray(), requestCode)
    }

    @Suppress("DEPRECATION")
    private fun requestLocationOnUiThread(requestId: Int) {
        val coarse = checkSelfPermission(android.Manifest.permission.ACCESS_COARSE_LOCATION) ==
            PackageManager.PERMISSION_GRANTED
        val fine = checkSelfPermission(android.Manifest.permission.ACCESS_FINE_LOCATION) ==
            PackageManager.PERMISSION_GRANTED
        if (!coarse && !fine) {
            nativeOnLocationResult(requestId, false, 0.0, 0.0, "Location permission denied")
            return
        }
        val manager = getSystemService(LOCATION_SERVICE) as? LocationManager
        if (manager == null) {
            nativeOnLocationResult(requestId, false, 0.0, 0.0, "Location service unavailable")
            return
        }
        val providers = mutableListOf<String>()
        if (fine) providers.add(LocationManager.GPS_PROVIDER)
        providers.add(LocationManager.NETWORK_PROVIDER)
        providers.add(LocationManager.PASSIVE_PROVIDER)
        val enabled = providers.filter { provider ->
            provider == LocationManager.PASSIVE_PROVIDER || try {
                manager.isProviderEnabled(provider)
            } catch (_: Exception) {
                false
            }
        }
        var best: Location? = null
        for (provider in enabled) {
            val location = try {
                manager.getLastKnownLocation(provider)
            } catch (_: SecurityException) {
                null
            } catch (_: Exception) {
                null
            }
            if (location != null && (best == null || location.time > best.time)) {
                best = location
            }
        }
        if (best != null) {
            nativeOnLocationResult(requestId, true, best.latitude, best.longitude, "")
            return
        }
        val provider = enabled.firstOrNull {
            it == LocationManager.GPS_PROVIDER || it == LocationManager.NETWORK_PROVIDER
        }
        if (provider == null) {
            nativeOnLocationResult(requestId, false, 0.0, 0.0, "No location provider enabled")
            return
        }
        activeLocationRequests.add(requestId)
        val mainHandler = Handler(Looper.getMainLooper())
        mainHandler.postDelayed({
            finishLocationRequest(requestId, null, "Location timed out")
        }, 9_000L)
        val listener = object : LocationListener {
            override fun onLocationChanged(location: Location) {
                finishLocationRequest(requestId, location, "")
            }

            @Suppress("DEPRECATION")
            override fun onStatusChanged(provider: String?, status: Int, extras: Bundle?) = Unit

            override fun onProviderEnabled(provider: String) = Unit

            override fun onProviderDisabled(provider: String) = Unit
        }
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                manager.getCurrentLocation(provider, null, mainExecutor) { location ->
                    if (location != null) {
                        finishLocationRequest(requestId, location, "")
                    } else {
                        finishLocationRequest(requestId, null, "No location fix available")
                    }
                }
            } else {
                manager.requestSingleUpdate(provider, listener, Looper.getMainLooper())
            }
        } catch (_: SecurityException) {
            finishLocationRequest(requestId, null, "Location permission denied")
        } catch (error: Exception) {
            finishLocationRequest(requestId, null, error.message ?: "Location unavailable")
        }
    }

    private fun finishLocationRequest(requestId: Int, location: Location?, error: String) {
        if (!activeLocationRequests.remove(requestId)) return
        nativeOnLocationResult(
            requestId,
            location != null,
            location?.latitude ?: 0.0,
            location?.longitude ?: 0.0,
            error,
        )
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        val requestId = pendingPermissions.remove(requestCode) ?: return
        val granted = grantResults.isNotEmpty() &&
            grantResults.any { it == PackageManager.PERMISSION_GRANTED }
        nativeOnPermissionResult(requestId, granted)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            SystemUi.hide(window)
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.keyCode == KeyEvent.KEYCODE_BACK) {
            if (event.action == KeyEvent.ACTION_UP && drawer?.isShowing == true) {
                closeDrawer()
            }
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
    override fun onBackPressed() {
        // A home app stays on Home when Back is pressed; dismiss the drawer if it is open.
        if (drawer?.isShowing == true) {
            closeDrawer()
        }
    }

    private fun isHomeIntent(intent: Intent?): Boolean {
        if (intent?.action != Intent.ACTION_MAIN) return false
        val categories = intent.categories
        return categories != null && categories.contains(Intent.CATEGORY_HOME)
    }

    private fun showAppDrawer() {
        if (drawer?.isShowing == true) {
            return
        }
        val appDrawer = AppDrawer(this) { drawer = null }
        drawer = appDrawer
        appDrawer.show()
    }

    private fun closeDrawer() {
        drawer?.dismiss()
    }

    private fun registerBatteryReceiver() {
        unregisterBatteryReceiver()
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) {
                updateKeepAwake(intent)
            }
        }
        batteryReceiver = receiver
        val sticky = try {
            registerReceiver(receiver, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        } catch (_: Exception) {
            null
        }
        if (sticky != null) {
            updateKeepAwake(sticky)
        }
    }

    private fun unregisterBatteryReceiver() {
        val receiver = batteryReceiver ?: return
        batteryReceiver = null
        try {
            unregisterReceiver(receiver)
        } catch (_: Exception) {
            // Already unregistered while the activity was going away.
        }
    }

    private fun updateKeepAwake(intent: Intent?) {
        if (intent == null) return
        val plugged = intent.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0
        val status = intent.getIntExtra(BatteryManager.EXTRA_STATUS, -1)
        val charging = plugged ||
            status == BatteryManager.BATTERY_STATUS_CHARGING ||
            status == BatteryManager.BATTERY_STATUS_FULL
        if (charging) {
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        } else {
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
    }
}
