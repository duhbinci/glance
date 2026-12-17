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
    use jni::objects::{JByteArray, JClass, JString};
    use jni::sys::{jboolean, jint};
    use jni::{Env, JValue};

    fn with_env<T>(
        callback: impl FnOnce(&mut Env<'_>) -> jni::errors::Result<T>,
    ) -> Result<T, String> {
        let vm = jni::JavaVM::singleton().map_err(|error| error.to_string())?;
        match vm.attach_current_thread(callback) {
            Ok(value) => Ok(value),
            Err(error) => Err(error.to_string()),
        }
    }

    pub(super) fn data_dir() -> Result<String, String> {
        with_env(|env| {
            let value = env.call_static_method(
                jni::jni_str!("dev/duhbinci/glance/GlancePairing"),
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
            let result = env.call_static_method(
                jni::jni_str!("dev/duhbinci/glance/GlancePairing"),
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
            let result = env.call_static_method(
                jni::jni_str!("dev/duhbinci/glance/GlancePairing"),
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
            let result = env.call_static_method(
                jni::jni_str!("dev/duhbinci/glance/GlancePairing"),
                jni::jni_str!("startScanner"),
                jni::jni_sig!("()Z"),
                &[],
            )?;
            result.z()
        })
    }

    pub(super) fn haptic(kind: i32) -> Result<(), String> {
        with_env(|env| {
            env.call_static_method(
                jni::jni_str!("dev/duhbinci/glance/GlanceActivity"),
                jni::jni_str!("haptic"),
                jni::jni_sig!("(I)V"),
                &[JValue::Int(kind)],
            )?;
            Ok(())
        })
    }

    pub(super) fn stop_qr_scanner() -> Result<(), String> {
        with_env(|env| {
            env.call_static_method(
                jni::jni_str!("dev/duhbinci/glance/GlancePairing"),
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
