package dev.duhbinci.glance

import android.Manifest
import android.app.Activity
import android.app.Dialog
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Rect
import android.hardware.Camera
import android.net.ConnectivityManager
import android.net.Network
import android.os.SystemClock
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.view.Gravity
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewGroup
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.TextView
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Android platform services for Glance pairing: app data folder, Android Keystore
 * secret encryption, camera QR frames and network change notifications.
 */
object GlancePairing {
    private const val KEY_ALIAS = "glance.pairing.secrets"
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val FRAME_INTERVAL_MS = 200L

    private var activity: Activity? = null
    private var appContext: Context? = null
    private var scannerDialog: Dialog? = null
    private var scannerCamera: Camera? = null
    private var networkRegistered = false
    private var lastFrameAt = 0L
    private var frameRotation = 0

    @JvmStatic
    fun attach(activity: Activity) {
        this.activity = activity
        this.appContext = activity.applicationContext
        registerNetworkCallback(activity.applicationContext)
    }

    @JvmStatic
    fun detach(activity: Activity) {
        if (this.activity === activity) {
            closeScanner()
            this.activity = null
        }
    }

    @JvmStatic
    fun dataDir(): String = (activity ?: appContext)?.filesDir?.absolutePath ?: ""

    @JvmStatic
    fun secretSave(path: String, value: String): Boolean {
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, getOrCreateKey())
            val iv = cipher.iv
            val ciphertext = cipher.doFinal(value.toByteArray(Charsets.UTF_8))
            val file = File(path)
            file.parentFile?.mkdirs()
            file.outputStream().use { out ->
                out.write(iv.size)
                out.write(iv)
                out.write(ciphertext)
            }
            true
        } catch (_: Throwable) {
            false
        }
    }

    @JvmStatic
    fun secretLoad(path: String): String? {
        val file = File(path)
        if (!file.exists()) {
            return null
        }
        return try {
            val bytes = file.readBytes()
            if (bytes.size < 2) {
                return null
            }
            val ivLength = bytes[0].toInt() and 0xff
            if (ivLength <= 0 || bytes.size < 1 + ivLength) {
                return null
            }
            val iv = bytes.copyOfRange(1, 1 + ivLength)
            val ciphertext = bytes.copyOfRange(1 + ivLength, bytes.size)
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, getOrCreateKey(), GCMParameterSpec(128, iv))
            String(cipher.doFinal(ciphertext), Charsets.UTF_8)
        } catch (_: Throwable) {
            null
        }
    }

    private fun getOrCreateKey(): SecretKey {
        val keyStore = KeyStore.getInstance("AndroidKeyStore")
        keyStore.load(null)
        val existing = keyStore.getKey(KEY_ALIAS, null) as? SecretKey
        if (existing != null) {
            return existing
        }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setRandomizedEncryptionRequired(true)
            .build()
        generator.init(spec)
        return generator.generateKey()
    }

    @JvmStatic
    fun startScanner(): Boolean {
        val act = activity ?: return false
        if (act.checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            return false
        }
        act.runOnUiThread { showScanner(act) }
        return true
    }

    @JvmStatic
    fun stopScanner() {
        activity?.runOnUiThread { closeScanner() } ?: closeScanner()
    }

    private fun showScanner(act: Activity) {
        if (scannerDialog?.isShowing == true) {
            return
        }
        val root = FrameLayout(act).apply {
            setBackgroundColor(Color.BLACK)
        }
        val surface = SurfaceView(act)
        root.addView(
            surface,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            ),
        )
        val density = act.resources.displayMetrics.density
        val hint = TextView(act).apply {
            text = "Point at the helper's pairing QR code"
            setTextColor(Color.WHITE)
            textSize = 20f
            gravity = Gravity.CENTER
            setBackgroundColor(Color.argb(150, 0, 0, 0))
            setPadding(0, (16 * density).toInt(), 0, (16 * density).toInt())
        }
        root.addView(
            hint,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP or Gravity.CENTER_HORIZONTAL,
            ),
        )
        val dialog = Dialog(act, android.R.style.Theme_Black_NoTitleBar_Fullscreen)
        dialog.setContentView(root)
        dialog.window?.addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN)
        dialog.setOnDismissListener {
            closeScanner()
        }
        scannerDialog = dialog
        surface.holder.addCallback(
            object : SurfaceHolder.Callback {
                override fun surfaceCreated(holder: SurfaceHolder) {
                    openCamera(act, root, surface)
                }

                override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {}

                override fun surfaceDestroyed(holder: SurfaceHolder) {
                    releaseCamera()
                }
            },
        )
        dialog.show()
    }

    private fun openCamera(act: Activity, root: FrameLayout, surface: SurfaceView) {
        try {
            val camera = Camera.open() ?: return
            scannerCamera = camera
            camera.setPreviewDisplay(surface.holder)
            val parameters = camera.parameters
            val sizes = parameters.supportedPreviewSizes
            val chosen = sizes
                .filter { it.width * it.height <= 1280 * 720 }
                .maxByOrNull { it.width * it.height }
                ?: sizes.firstOrNull()
            val previewWidth = chosen?.width ?: 640
            val previewHeight = chosen?.height ?: 480
            parameters.setPreviewSize(previewWidth, previewHeight)
            camera.parameters = parameters
            tuneForCodes(camera)
            val info = Camera.CameraInfo()
            var rotation = 0
            try {
                Camera.getCameraInfo(0, info)
                rotation = displayRotation(act, info)
                camera.setDisplayOrientation(rotation)
            } catch (_: Throwable) {
            }
            frameRotation = rotation
            fitPreview(root, surface, previewWidth, previewHeight, rotation)
            val bufferSize = previewWidth * previewHeight * 3 / 2
            camera.addCallbackBuffer(ByteArray(bufferSize))
            camera.setPreviewCallbackWithBuffer { data, cam ->
                if (data != null) {
                    var closed = false
                    try {
                        val now = SystemClock.elapsedRealtime()
                        if (now - lastFrameAt >= FRAME_INTERVAL_MS) {
                            lastFrameAt = now
                            val lumaSize = previewWidth * previewHeight
                            val luma = ByteArray(lumaSize)
                            System.arraycopy(data, 0, luma, 0, minOf(lumaSize, data.size))
                            val (upright, uprightWidth, uprightHeight) =
                                rotateLuma(luma, previewWidth, previewHeight, frameRotation)
                            if (nativeQrFrame(upright, uprightWidth, uprightHeight)) {
                                closed = true
                                act.runOnUiThread { closeScanner() }
                            }
                        }
                    } catch (_: Throwable) {
                    }
                    if (!closed) {
                        try {
                            cam.addCallbackBuffer(data)
                        } catch (_: Throwable) {
                        }
                    }
                }
            }
            camera.startPreview()
        } catch (_: Throwable) {
            releaseCamera()
        }
    }

    /**
     * Keeps the camera focused, and sets focus and exposure by the middle of the picture: a bright
     * screen in a dark room is burnt out otherwise. Does nothing on cameras without these modes.
     */
    private fun tuneForCodes(camera: Camera) {
        try {
            val parameters = camera.parameters
            val modes = parameters.supportedFocusModes.orEmpty()
            listOf(
                Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE,
                Camera.Parameters.FOCUS_MODE_CONTINUOUS_VIDEO,
            ).firstOrNull { it in modes }?.let { parameters.focusMode = it }
            val middle = Rect(-300, -300, 300, 300)
            if (parameters.maxNumFocusAreas > 0) {
                parameters.focusAreas = listOf(Camera.Area(middle, 1000))
            }
            if (parameters.maxNumMeteringAreas > 0) {
                parameters.meteringAreas = listOf(Camera.Area(middle, 1000))
            }
            camera.parameters = parameters
        } catch (_: Throwable) {
        }
    }

    /** Sizes the preview to the camera's own shape, so the picture is not stretched. */
    private fun fitPreview(
        root: FrameLayout,
        surface: SurfaceView,
        previewWidth: Int,
        previewHeight: Int,
        rotation: Int,
    ) {
        val turned = rotation % 180 != 0
        val width = if (turned) previewHeight else previewWidth
        val height = if (turned) previewWidth else previewHeight
        if (root.width <= 0 || root.height <= 0) return
        val scale = minOf(root.width.toFloat() / width, root.height.toFloat() / height)
        surface.layoutParams = FrameLayout.LayoutParams(
            (width * scale).toInt(),
            (height * scale).toInt(),
            Gravity.CENTER,
        )
    }

    /** Rotation that makes the camera preview (and frame data) upright on this screen. */
    private fun displayRotation(act: Activity, info: Camera.CameraInfo): Int {
        val degrees = when (act.windowManager.defaultDisplay.rotation) {
            Surface.ROTATION_90 -> 90
            Surface.ROTATION_180 -> 180
            Surface.ROTATION_270 -> 270
            else -> 0
        }
        return if (info.facing == Camera.CameraInfo.CAMERA_FACING_FRONT) {
            (360 - (info.orientation + degrees) % 360) % 360
        } else {
            (info.orientation - degrees + 360) % 360
        }
    }

    /** Rotates the luma plane clockwise so the QR decoder sees an upright frame. */
    private fun rotateLuma(
        data: ByteArray,
        width: Int,
        height: Int,
        degrees: Int,
    ): Triple<ByteArray, Int, Int> {
        val turn = ((degrees % 360) + 360) % 360
        if (turn == 0) return Triple(data, width, height)
        val outWidth = if (turn == 180) width else height
        val outHeight = if (turn == 180) height else width
        val out = ByteArray(width * height)
        for (y in 0 until height) {
            for (x in 0 until width) {
                val source = y * width + x
                val target = when (turn) {
                    90 -> x * outWidth + (height - 1 - y)
                    180 -> (height - 1 - y) * width + (width - 1 - x)
                    else -> (width - 1 - x) * outWidth + y
                }
                out[target] = data[source]
            }
        }
        return Triple(out, outWidth, outHeight)
    }

    private fun releaseCamera() {
        val camera = scannerCamera
        scannerCamera = null
        if (camera != null) {
            try {
                camera.setPreviewCallbackWithBuffer(null)
                camera.stopPreview()
            } catch (_: Throwable) {
            }
            try {
                camera.release()
            } catch (_: Throwable) {
            }
        }
    }

    private fun closeScanner() {
        val dialog = scannerDialog
        scannerDialog = null
        releaseCamera()
        if (dialog != null) {
            try {
                if (dialog.isShowing) {
                    dialog.dismiss()
                }
            } catch (_: Throwable) {
            }
        }
    }

    private fun registerNetworkCallback(context: Context) {
        if (networkRegistered) {
            return
        }
        try {
            val manager = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
                ?: return
            manager.registerDefaultNetworkCallback(
                object : ConnectivityManager.NetworkCallback() {
                    override fun onAvailable(network: Network) {
                        try {
                            nativeNetworkChanged()
                        } catch (_: Throwable) {
                        }
                    }
                },
            )
            networkRegistered = true
        } catch (_: Throwable) {
        }
    }

    @JvmStatic
    private external fun nativeQrFrame(data: ByteArray, width: Int, height: Int): Boolean

    @JvmStatic
    private external fun nativeNetworkChanged()
}
