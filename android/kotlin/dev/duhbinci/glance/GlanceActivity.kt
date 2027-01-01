package dev.duhbinci.glance

import android.app.KeyguardManager
import android.app.NativeActivity
import android.app.PendingIntent
import android.app.role.RoleManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.content.pm.Signature
import android.content.res.Configuration
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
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
import java.util.concurrent.atomic.AtomicInteger

/** Hosts the Slint NativeActivity, keeps it as a home app, and provides the Android app drawer. */
class GlanceActivity : NativeActivity() {
    private var drawer: AppDrawer? = null
    private var batteryReceiver: BroadcastReceiver? = null
    private val lightListener = object : SensorEventListener {
        // The sensor reports only changes, so every reading is kept, 0 lux included.
        override fun onSensorChanged(event: SensorEvent) {
            lux = event.values[0]
        }

        override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) = Unit
    }
    private var lockReceiverRegistered = false

    /** Android's own lock screen came up since the screen last went off. */
    private var lockScreenSeen = false

    /** Rust wants the clock over the lock screen. */
    private var overLock = false
    private val lockReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            if (intent?.action == Intent.ACTION_SCREEN_OFF) {
                // The app drawer would otherwise show over the lock screen together with this window.
                closeDrawer()
                phoneLocked = true
                lockScreenSeen = false
            } else if (intent?.action == Intent.ACTION_USER_PRESENT && isSecure()) {
                phoneLocked = false
            } else {
                readLock()
                // Android brings its buttons back when the screen comes on.
                SystemUi.hide(window)
                window.decorView.postDelayed({ SystemUi.hide(window) }, 700)
            }
        }
    }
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
        init {
            // NativeActivity opens the library itself, which does not register its JNI methods with the
            // app class loader. Loading it here lets the `external fun` calls (permission, location and
            // scan results) find their Rust implementations instead of throwing UnsatisfiedLinkError.
            try {
                System.loadLibrary("glance_android")
            } catch (_: UnsatisfiedLinkError) {
                // Leave the failure to the NativeActivity loader, which reports the real cause.
            }
        }

        private const val INSTALL_ACTION = "dev.duhbinci.glance.INSTALL_STATUS"
        private const val MAX_MANIFEST_BYTES = 256 * 1024
        private const val MAX_APK_BYTES = 256L * 1024L * 1024L
        private var instance: GlanceActivity? = null
        private const val LOCATION_FRESH_MS = 30L * 60L * 1000L
        private const val LOCATION_TIMEOUT_MS = 9_000L
        private const val ROLE_REQUEST_CODE = 0x2000

        /** Bits returned by [takeEvents]; Rust polls them so nothing is lost before the UI is ready. */
        private const val EVENT_LAUNCHER = 1
        private const val EVENT_HOME = 2
        private const val EVENT_BACK = 4
        private const val EVENT_RESUMED = 8
        private val events = AtomicInteger(0)

        private fun postEvent(bit: Int) {
            // Launcher and Home entries replace each other: the latest one wins.
            val clear = when (bit) {
                EVENT_LAUNCHER -> EVENT_HOME
                EVENT_HOME -> EVENT_LAUNCHER
                else -> 0
            }
            events.updateAndGet { (it and clear.inv()) or bit }
        }

        /** Returns and clears the pending launch, back and resume events. */
        @JvmStatic
        fun takeEvents(): Int = events.getAndSet(0)

        /** Records a MAIN launch from the app icon or the Home button; VIEW and history launches are ignored. */
        private fun recordLaunch(intent: Intent?) {
            if (intent?.action != Intent.ACTION_MAIN) return
            if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
            val categories = intent.categories ?: return
            if (categories.contains(Intent.CATEGORY_HOME)) {
                postEvent(EVENT_HOME)
            } else if (categories.contains(Intent.CATEGORY_LAUNCHER)) {
                postEvent(EVENT_LAUNCHER)
            }
        }

        /** True when Glance is the app Android resolves for the Home button. */
        @JvmStatic
        fun isDefaultHome(): Boolean {
            val activity = instance ?: return false
            val intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
            val resolved = try {
                activity.packageManager.resolveActivity(intent, PackageManager.MATCH_DEFAULT_ONLY)
            } catch (_: Exception) {
                null
            }
            return resolved?.activityInfo?.packageName == activity.packageName
        }

        /** Sends the task to the background, back to the launcher or the previous app. */
        @JvmStatic
        fun leaveApp(): Boolean {
            val activity = instance ?: return false
            activity.runOnUiThread { activity.moveTaskToBack(true) }
            return true
        }

        /** Asks to become the default home app. Only called from a user tap. */
        @JvmStatic
        fun requestDefaultHome(): Boolean {
            val activity = instance ?: return false
            if (activity.isFinishing || activity.isDestroyed) return false
            activity.runOnUiThread { activity.requestDefaultHomeOnUiThread() }
            return true
        }

        /** Current host activity for Kotlin platform bridges. */
        @JvmStatic
        fun current(): GlanceActivity? = instance

        /** Window brightness behind the night clock. */
        private const val NIGHT_BRIGHTNESS = 0.02f

        @Volatile
        private var lux = -1f

        /** The last light reading in lux, or -1 without one. */
        @JvmStatic
        fun lightLux(): Float = lux

        @Volatile
        private var phoneLocked = false

        /**
         * True from the moment the screen goes off until the phone is unlocked. A phone without a
         * lock screen counts as locked until the clock is touched.
         */
        @JvmStatic
        fun isPhoneLocked(): Boolean = phoneLocked

        /**
         * Lets this window show over the lock screen. Rust turns it on only once the clock covers the
         * dashboard, and off before the dashboard comes back.
         */
        @JvmStatic
        fun setOverLock(on: Boolean) {
            instance?.runOnUiThread {
                val activity = instance ?: return@runOnUiThread
                activity.overLock = on
                activity.applyOverLock()
            }
        }

        /** Asks for the PIN, pattern or fingerprint, or just unlocks a phone without one. */
        @JvmStatic
        fun unlockPhone() {
            instance?.runOnUiThread {
                val activity = instance ?: return@runOnUiThread
                if (!activity.isLockScreenUp()) {
                    phoneLocked = false
                    return@runOnUiThread
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    activity.getSystemService(KeyguardManager::class.java)
                        ?.requestDismissKeyguard(activity, null)
                } else {
                    // Android then shows its own lock screen again.
                    setOverLock(false)
                }
            }
        }

        /** Dims this window for the night clock, or follows the phone's own brightness again. */
        @JvmStatic
        fun setNightDim(on: Boolean) {
            instance?.runOnUiThread {
                val window = instance?.window ?: return@runOnUiThread
                window.attributes = window.attributes.apply {
                    screenBrightness =
                        if (on) NIGHT_BRIGHTNESS else WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
                }
            }
        }

        /** Plays a haptic tick on the UI thread; see [Haptics] for the kinds. */
        @JvmStatic
        fun haptic(kind: Int) {
            instance?.runOnUiThread {
                val activity = instance ?: return@runOnUiThread
                if (!activity.isFinishing && !activity.isDestroyed) {
                    Haptics.perform(activity.window.decorView, kind)
                }
            }
        }

        @JvmStatic
        fun openAppDrawer() {
            instance?.runOnUiThread {
                val activity = instance ?: return@runOnUiThread
                if (!activity.isFinishing && !activity.isDestroyed) {
                    activity.showAppDrawer()
                }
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

        /** Make and model, by which a paired computer finds the settings of this phone. */
        @JvmStatic
        fun deviceModel(): String = "${Build.MANUFACTURER} ${Build.MODEL}"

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
                return "Turn on \"Allow from this source\" and accept the warning, then come back and tap " +
                    "Install. If Glance restarts, tap Check now first; the download is kept."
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
        // The Slint/Android native thread starts inside super.onCreate and immediately reads
        // the app's data and cache directories through these statics; publish them first.
        instance = this
        GlancePairing.attach(this)
        super.onCreate(savedInstanceState)
        if (CrashGuard.shouldEnterSafeMode(this)) {
            startActivity(Intent(this, SafeActivity::class.java))
            finish()
            return
        }
        recordLaunch(intent)
        val filter = IntentFilter(INSTALL_ACTION)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            registerReceiver(installReceiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            registerReceiver(installReceiver, filter)
        }
        installReceiverRegistered = true
        readLock()
        val lockFilter = IntentFilter(Intent.ACTION_SCREEN_OFF).apply {
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_USER_PRESENT)
        }
        // Only Android itself can send these.
        registerReceiver(lockReceiver, lockFilter)
        lockReceiverRegistered = true
        SystemUi.configure(window)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        recordLaunch(intent)
        if (isHomeIntent(intent)) {
            closeDrawer()
            if (!isLockScreenUp()) phoneLocked = false
        }
    }

    override fun onResume() {
        super.onResume()
        readLock()
        SystemUi.hide(window)
        registerBatteryReceiver()
        val sensors = getSystemService(Context.SENSOR_SERVICE) as? SensorManager
        sensors?.getDefaultSensor(Sensor.TYPE_LIGHT)?.let {
            sensors.registerListener(lightListener, it, SensorManager.SENSOR_DELAY_NORMAL)
        }
        drawer?.refresh()
        postEvent(EVENT_RESUMED)
    }

    override fun onPause() {
        unregisterBatteryReceiver()
        (getSystemService(Context.SENSOR_SERVICE) as? SensorManager)?.unregisterListener(lightListener)
        lux = -1f
        super.onPause()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        SystemUi.hide(window)
    }

    override fun onDestroy() {
        closeDrawer()
        unregisterBatteryReceiver()
        if (lockReceiverRegistered) {
            unregisterReceiver(lockReceiver)
            lockReceiverRegistered = false
        }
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

    /**
     * Answers [requestId] exactly once. A last-known fix under 30 minutes old is used as is.
     * Otherwise a fresh fix is requested (network first for speed, then GPS), and when that
     * fails or times out the newest last-known fix of any age is used. Callers round the
     * result to one decimal, and no finer permission than before is requested.
     */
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
        // Network first (fast, and enough for 11 km), then GPS when fine access is granted.
        val liveProviders = mutableListOf(LocationManager.NETWORK_PROVIDER)
        if (fine) liveProviders.add(LocationManager.GPS_PROVIDER)
        val enabled = liveProviders.filter { provider ->
            try {
                manager.isProviderEnabled(provider)
            } catch (_: Exception) {
                false
            }
        }
        var newest: Location? = null
        for (provider in enabled + LocationManager.PASSIVE_PROVIDER) {
            val location = try {
                manager.getLastKnownLocation(provider)
            } catch (_: Exception) {
                null
            }
            if (location != null && (newest == null || location.time > newest.time)) {
                newest = location
            }
        }
        val age = newest?.let { System.currentTimeMillis() - it.time }
        if (newest != null && age != null && age in 0..LOCATION_FRESH_MS) {
            nativeOnLocationResult(requestId, true, newest.latitude, newest.longitude, "")
            return
        }
        if (enabled.isEmpty()) {
            if (newest != null) {
                nativeOnLocationResult(requestId, true, newest.latitude, newest.longitude, "")
            } else {
                nativeOnLocationResult(requestId, false, 0.0, 0.0, "No location provider enabled")
            }
            return
        }
        val fallback = newest
        activeLocationRequests.add(requestId)
        val mainHandler = Handler(Looper.getMainLooper())
        val listeners = mutableListOf<LocationListener>()
        val cancels = mutableListOf<android.os.CancellationSignal>()
        var index = 0
        var timeout: Runnable? = null
        fun finish(location: Location?, error: String) {
            if (!activeLocationRequests.remove(requestId)) return
            timeout?.let { mainHandler.removeCallbacks(it) }
            for (listener in listeners) {
                try {
                    manager.removeUpdates(listener)
                } catch (_: Exception) {
                }
            }
            for (signal in cancels) {
                try {
                    signal.cancel()
                } catch (_: Exception) {
                }
            }
            val result = location ?: fallback
            if (result != null) {
                nativeOnLocationResult(requestId, true, result.latitude, result.longitude, "")
            } else {
                nativeOnLocationResult(requestId, false, 0.0, 0.0, error)
            }
        }
        val whole = Runnable { finish(null, "Location timed out") }
        timeout = whole
        mainHandler.postDelayed(whole, LOCATION_TIMEOUT_MS)

        // Tries the providers one after another; the shared timeout bounds the whole chain.
        fun tryNext(lastError: String) {
            if (!activeLocationRequests.contains(requestId)) return
            if (index >= enabled.size) {
                finish(null, lastError)
                return
            }
            val provider = enabled[index++]
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    val signal = android.os.CancellationSignal()
                    cancels.add(signal)
                    manager.getCurrentLocation(provider, signal, mainExecutor) { location ->
                        if (location != null) finish(location, "") else tryNext("No location fix available")
                    }
                } else {
                    val listener = object : LocationListener {
                        override fun onLocationChanged(location: Location) {
                            finish(location, "")
                        }

                        @Suppress("DEPRECATION")
                        override fun onStatusChanged(provider: String?, status: Int, extras: Bundle?) = Unit

                        override fun onProviderEnabled(provider: String) = Unit

                        override fun onProviderDisabled(provider: String) = Unit
                    }
                    listeners.add(listener)
                    manager.requestSingleUpdate(provider, listener, Looper.getMainLooper())
                }
            } catch (_: SecurityException) {
                finish(null, "Location permission denied")
            } catch (error: Exception) {
                tryNext(error.message ?: "Location unavailable")
            }
        }
        tryNext("No location fix available")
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
            readLock()
            SystemUi.hide(window)
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.keyCode == KeyEvent.KEYCODE_BACK) {
            if (event.action == KeyEvent.ACTION_UP) {
                handleBack()
            }
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
    override fun onBackPressed() {
        handleBack()
    }

    /** Dismisses the drawer, otherwise lets Rust close overlays or leave the configuration screen. */
    private fun handleBack() {
        if (drawer?.isShowing == true) {
            closeDrawer()
        } else {
            postEvent(EVENT_BACK)
        }
    }

    @Suppress("DEPRECATION")
    private fun requestDefaultHomeOnUiThread() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            try {
                val roles = getSystemService(RoleManager::class.java)
                if (roles != null && roles.isRoleAvailable(RoleManager.ROLE_HOME)) {
                    if (!roles.isRoleHeld(RoleManager.ROLE_HOME)) {
                        startActivityForResult(
                            roles.createRequestRoleIntent(RoleManager.ROLE_HOME),
                            ROLE_REQUEST_CODE,
                        )
                    }
                    return
                }
            } catch (_: Exception) {
                // Fall through to the system settings screen.
            }
        }
        for (action in listOf(Settings.ACTION_HOME_SETTINGS, Settings.ACTION_MANAGE_DEFAULT_APPS_SETTINGS)) {
            try {
                startActivity(Intent(action).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                return
            } catch (_: Exception) {
                // Try the next screen.
            }
        }
        Toast.makeText(
            this,
            "Open Android Settings, Apps, Default apps, Home app and choose Glance",
            Toast.LENGTH_LONG,
        ).show()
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

    private fun isLockScreenUp(): Boolean =
        (getSystemService(Context.KEYGUARD_SERVICE) as? KeyguardManager)?.isKeyguardLocked == true

    private fun isSecure(): Boolean =
        (getSystemService(Context.KEYGUARD_SERVICE) as? KeyguardManager)?.isKeyguardSecure == true

    /**
     * Only while a lock screen is up: some phones show their "pocket mode" warning over any app that
     * may show there, also when no lock screen is set.
     */
    private fun applyOverLock() {
        val on = overLock && isLockScreenUp()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
            setShowWhenLocked(on)
        } else {
            @Suppress("DEPRECATION")
            val flag = WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED
            if (on) window.addFlags(flag) else window.clearFlags(flag)
        }
    }

    private fun readLock() {
        if (isLockScreenUp()) {
            lockScreenSeen = true
            phoneLocked = true
        } else if (lockScreenSeen) {
            lockScreenSeen = false
            phoneLocked = false
        }
        applyOverLock()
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
