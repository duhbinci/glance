//! JNI bridge to the Android-only Kotlin `GlancePairing` helper.
//!
//! On desktop and in tests these functions are harmless stubs. On Android they
//! call Kotlin for the app data folder, Android Keystore encryption, the camera
//! QR scanner and network change notifications.

use std::sync::{Mutex, OnceLock};

type NetworkListener = Box<dyn Fn() + Send + Sync + 'static>;

static NETWORK_LISTENER: OnceLock<Mutex<Option<NetworkListener>>> = OnceLock::new();

fn network_slot() -> &'static Mutex<Option<NetworkListener>> {
    NETWORK_LISTENER.get_or_init(|| Mutex::new(None))
}

/// Registers or clears the callback run when Android reports a network change.
pub fn set_network_listener(listener: Option<NetworkListener>) {
    let mut slot = match network_slot().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    *slot = listener;
}

/// Runs the registered network-change callback, if any.
pub fn dispatch_network_changed() {
    let slot = match network_slot().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(callback) = slot.as_ref() {
        callback();
    }
}

/// Returns the app's private files folder on Android, if available.
pub fn data_dir() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        imp::data_dir().ok()
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

/// Encrypts and saves secret text through the Android Keystore.
pub fn secret_save(path: &str, value: &str) -> Result<bool, String> {
    #[cfg(target_os = "android")]
    {
        imp::secret_save(path, value)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (path, value);
        Err("Android Keystore is only available on Android".to_owned())
    }
}

/// Loads and decrypts secret text through the Android Keystore.
pub fn secret_load(path: &str) -> Result<Option<String>, String> {
    #[cfg(target_os = "android")]
    {
        imp::secret_load(path)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = path;
        Err("Android Keystore is only available on Android".to_owned())
    }
}

/// Starts the Android camera QR scanner dialog.
pub fn start_qr_scanner() -> bool {
    #[cfg(target_os = "android")]
    {
        imp::start_qr_scanner().unwrap_or(false)
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// Stops the Android camera QR scanner dialog.
pub fn stop_qr_scanner() {
    #[cfg(target_os = "android")]
    {
        let _ = imp::stop_qr_scanner();
    }
}

/// The last light reading in lux; `None` without a sensor or while the app is away.
pub fn light_lux() -> Option<f32> {
    #[cfg(target_os = "android")]
    {
        imp::light_lux().ok().filter(|lux| *lux >= 0.0)
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

/// True from the screen going off until the phone is unlocked or, without a lock screen, touched.
pub fn phone_locked() -> bool {
    #[cfg(target_os = "android")]
    {
        imp::phone_locked().unwrap_or(false)
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// Lets the app show over the lock screen. Only ever on while the clock covers the dashboard.
pub fn set_show_when_locked(on: bool) {
    #[cfg(target_os = "android")]
    {
        let _ = imp::set_show_when_locked(on);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = on;
    }
}

/// Asks Android to unlock the phone, with its own PIN or fingerprint screen.
pub fn unlock_phone() {
    #[cfg(target_os = "android")]
    {
        let _ = imp::unlock_phone();
    }
}

/// Dims the app's window for the night clock, or hands the brightness back to the phone.
pub fn set_night_dim(on: bool) {
    #[cfg(target_os = "android")]
    {
        let _ = imp::set_night_dim(on);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = on;
    }
}

/// Plays a haptic tick on Android through the activity view; does nothing elsewhere.
///
/// `kind` is `world_dial::HAPTIC_STEP` (0) or `world_dial::HAPTIC_SELECT` (2). The phone's
/// touch feedback setting decides whether anything is felt.
pub fn haptic(kind: i32) {
    #[cfg(target_os = "android")]
    {
        let _ = imp::haptic(kind);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = kind;
    }
}

#[cfg(target_os = "android")]
mod imp {
    use std::sync::OnceLock;

    use jni::objects::{Global, JByteArray, JClass, JString};
    use jni::sys::{jboolean, jint};
    use jni::{Env, JValue};

    static PAIRING_CLASS: OnceLock<Global<JClass<'static>>> = OnceLock::new();
    static ACTIVITY_CLASS: OnceLock<Global<JClass<'static>>> = OnceLock::new();
    static CALENDAR_BRIDGE_CLASS: OnceLock<Global<JClass<'static>>> = OnceLock::new();

    /// Returns the cached `GlancePairing` class. The global reference is created
    /// once — usually from `JNI_OnLoad`, on the thread that loads the library —
    /// and then stays valid on every thread, including worker threads where a
    /// class-name lookup would only see the bootstrap class loader.
    pub(super) fn pairing_class(
        env: &mut Env<'_>,
    ) -> Result<&'static Global<JClass<'static>>, jni::errors::Error> {
        cached_class(
            &PAIRING_CLASS,
            env,
            jni::jni_str!("dev/duhbinci/glance/GlancePairing"),
        )
    }

    /// Returns the cached `GlanceActivity` class; see [`pairing_class`].
    pub(super) fn activity_class(
        env: &mut Env<'_>,
    ) -> Result<&'static Global<JClass<'static>>, jni::errors::Error> {
        cached_class(
            &ACTIVITY_CLASS,
            env,
            jni::jni_str!("dev/duhbinci/glance/GlanceActivity"),
        )
    }

    /// Returns the cached `CalendarBridge` class; see [`pairing_class`].
    pub(super) fn calendar_bridge_class(
        env: &mut Env<'_>,
    ) -> Result<&'static Global<JClass<'static>>, jni::errors::Error> {
        cached_class(
            &CALENDAR_BRIDGE_CLASS,
            env,
            jni::jni_str!("dev/duhbinci/glance/CalendarBridge"),
        )
    }

    fn cached_class(
        slot: &'static OnceLock<Global<JClass<'static>>>,
        env: &mut Env<'_>,
        name: &jni::strings::JNIStr,
    ) -> Result<&'static Global<JClass<'static>>, jni::errors::Error> {
        if let Some(class) = slot.get() {
            return Ok(class);
        }
        let class = env.find_class(name)?;
        let global = env.new_global_ref(class)?;
        Ok(slot.get_or_init(move || global))
    }

    /// Called by Android while `System.loadLibrary` runs, on a thread whose
    /// class loader resolves app classes. Warms the app class caches so worker
    /// threads never need a class-name lookup. Warming failures are ignored:
    /// the lazy path in `cached_class` still covers later UI-thread calls.
    #[allow(unsafe_code)]
    #[unsafe(no_mangle)]
    pub extern "C" fn JNI_OnLoad(
        vm: *mut jni::sys::JavaVM,
        _reserved: *mut std::ffi::c_void,
    ) -> jni::sys::jint {
        if vm.is_null() {
            return jni::sys::JNI_VERSION_1_6;
        }
        let vm = unsafe { jni::JavaVM::from_raw(vm) };
        let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            pairing_class(env).map(|_| ())?;
            activity_class(env).map(|_| ())?;
            calendar_bridge_class(env).map(|_| ())
        });
        jni::sys::JNI_VERSION_1_6
    }

    fn with_env<T>(
        callback: impl FnOnce(&mut Env<'_>) -> jni::errors::Result<T>,
    ) -> Result<T, String> {
        let vm = jni::JavaVM::singleton().map_err(|error| error.to_string())?;
        match vm.attach_current_thread(callback) {
            Ok(value) => Ok(value),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Resolves the app classes on the calling thread and stores them as global
    /// references, so worker threads never need a class-name lookup. Called at
    /// startup on the android_main thread, whose context class loader sees app
    /// classes. Each failure is independent and ignored: `cached_class` retries
    /// lazily on later calls.
    pub(super) fn warm_class_cache() {
        let _ = with_env(|env| {
            let _ = pairing_class(env);
            let _ = activity_class(env);
            let _ = calendar_bridge_class(env);
            Ok(())
        });
    }

    pub(super) fn data_dir() -> Result<String, String> {
        with_env(|env| {
            let class = pairing_class(env)?;
            let value = env.call_static_method(
                class,
                jni::jni_str!("dataDir"),
                jni::jni_sig!("()Ljava/lang/String;"),
                &[],
            )?;
            if value.is_null() {
                return Ok(String::new());
            }
            let obj = value.l()?;
            let text = env.cast_local::<JString>(obj)?;
            text.try_to_string(env)
        })
    }

    pub(super) fn secret_save(path: &str, value: &str) -> Result<bool, String> {
        with_env(|env| {
            let path_string = env.new_string(path)?;
            let value_string = env.new_string(value)?;
            let class = pairing_class(env)?;
            let result = env.call_static_method(
                class,
                jni::jni_str!("secretSave"),
                jni::jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Z"),
                &[JValue::Object(&path_string), JValue::Object(&value_string)],
            )?;
            result.z()
        })
    }

    pub(super) fn secret_load(path: &str) -> Result<Option<String>, String> {
        with_env(|env| {
            let path_string = env.new_string(path)?;
            let class = pairing_class(env)?;
            let result = env.call_static_method(
                class,
                jni::jni_str!("secretLoad"),
                jni::jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(&path_string)],
            )?;
            if result.is_null() {
                return Ok(None);
            }
            let obj = result.l()?;
            let text = env.cast_local::<JString>(obj)?;
            Ok(Some(text.try_to_string(env)?))
        })
    }

    pub(super) fn start_qr_scanner() -> Result<bool, String> {
        with_env(|env| {
            let class = pairing_class(env)?;
            let result = env.call_static_method(
                class,
                jni::jni_str!("startScanner"),
                jni::jni_sig!("()Z"),
                &[],
            )?;
            result.z()
        })
    }

    pub(super) fn light_lux() -> Result<f32, String> {
        with_env(|env| {
            let class = activity_class(env)?;
            env.call_static_method(class, jni::jni_str!("lightLux"), jni::jni_sig!("()F"), &[])?
                .f()
        })
    }

    pub(super) fn phone_locked() -> Result<bool, String> {
        with_env(|env| {
            let class = activity_class(env)?;
            env.call_static_method(
                class,
                jni::jni_str!("isPhoneLocked"),
                jni::jni_sig!("()Z"),
                &[],
            )?
            .z()
        })
    }

    pub(super) fn set_show_when_locked(on: bool) -> Result<(), String> {
        with_env(|env| {
            let class = activity_class(env)?;
            env.call_static_method(
                class,
                jni::jni_str!("setOverLock"),
                jni::jni_sig!("(Z)V"),
                &[JValue::Bool(on)],
            )?;
            Ok(())
        })
    }

    pub(super) fn unlock_phone() -> Result<(), String> {
        with_env(|env| {
            let class = activity_class(env)?;
            env.call_static_method(
                class,
                jni::jni_str!("unlockPhone"),
                jni::jni_sig!("()V"),
                &[],
            )?;
            Ok(())
        })
    }

    pub(super) fn set_night_dim(on: bool) -> Result<(), String> {
        with_env(|env| {
            let class = activity_class(env)?;
            env.call_static_method(
                class,
                jni::jni_str!("setNightDim"),
                jni::jni_sig!("(Z)V"),
                &[JValue::Bool(on)],
            )?;
            Ok(())
        })
    }

    pub(super) fn haptic(kind: i32) -> Result<(), String> {
        with_env(|env| {
            let class = activity_class(env)?;
            env.call_static_method(
                class,
                jni::jni_str!("haptic"),
                jni::jni_sig!("(I)V"),
                &[JValue::Int(kind)],
            )?;
            Ok(())
        })
    }

    pub(super) fn stop_qr_scanner() -> Result<(), String> {
        with_env(|env| {
            let class = pairing_class(env)?;
            env.call_static_method(
                class,
                jni::jni_str!("stopScanner"),
                jni::jni_sig!("()V"),
                &[],
            )?;
            Ok(())
        })
    }

    fn native_qr_frame_impl<'local>(
        env: &mut Env<'local>,
        _class: JClass<'local>,
        data: JByteArray<'local>,
        width: jint,
        height: jint,
    ) -> jni::errors::Result<jboolean> {
        if width <= 0 || height <= 0 {
            return Ok(false);
        }
        let bytes = env.convert_byte_array(&data)?;
        let found = crate::qr::decode_luma(width as usize, height as usize, &bytes)
            .map(|text| crate::qr::dispatch_uri(text))
            .unwrap_or(false);
        Ok(found)
    }

    fn native_network_changed_impl<'local>(
        _env: &mut Env<'local>,
        _class: JClass<'local>,
    ) -> jni::errors::Result<()> {
        super::dispatch_network_changed();
        Ok(())
    }

    const _: jni::NativeMethod = jni::native_method! {
        java_type = "dev.duhbinci.glance.GlancePairing",
        name = "nativeQrFrame",
        static = true,
        export = true,
        fn = native_qr_frame_impl,
        sig = (data: jbyte[], width: jint, height: jint) -> jboolean,
    };

    const _: jni::NativeMethod = jni::native_method! {
        java_type = "dev.duhbinci.glance.GlancePairing",
        name = "nativeNetworkChanged",
        static = true,
        export = true,
        fn = native_network_changed_impl,
        sig = () -> (),
    };
}

/// Returns the cached `GlanceActivity` class for JNI calls that may run on
/// worker threads, where a class-name lookup would fail.
#[cfg(target_os = "android")]
pub(crate) fn activity_class_for(
    env: &mut jni::Env<'_>,
) -> Result<&'static jni::objects::Global<jni::objects::JClass<'static>>, jni::errors::Error> {
    imp::activity_class(env)
}

/// Returns the cached `GlancePairing` class for JNI calls that may run on
/// worker threads, where a class-name lookup would fail.
#[cfg(target_os = "android")]
pub(crate) fn pairing_class_for(
    env: &mut jni::Env<'_>,
) -> Result<&'static jni::objects::Global<jni::objects::JClass<'static>>, jni::errors::Error> {
    imp::pairing_class(env)
}

/// Returns the cached `CalendarBridge` class for JNI calls that may run on
/// worker threads, where a class-name lookup would fail.
#[cfg(target_os = "android")]
pub(crate) fn calendar_bridge_class_for(
    env: &mut jni::Env<'_>,
) -> Result<&'static jni::objects::Global<jni::objects::JClass<'static>>, jni::errors::Error> {
    imp::calendar_bridge_class(env)
}

/// Warms the app class caches on the calling (UI) thread; safe to call early.
#[cfg(target_os = "android")]
pub fn warm_class_cache() {
    imp::warm_class_cache();
}
