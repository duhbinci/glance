//! Platform bridge for app directories, update downloads and APK installation.

use std::path::{Path, PathBuf};

/// Private app data directory for settings and future databases.
pub fn files_dir() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        android_no_arg_string("dataDir")
            .ok()
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }
    #[cfg(not(target_os = "android"))]
    {
        std::env::var_os("GLANCE_DATA_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }
}

/// App cache directory used for the temporary update manifest and APK.
pub fn cache_dir() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        android_no_arg_string("cacheDirPath")
            .ok()
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

/// Primary Android ABI of this build, matching release manifest artifact names.
pub fn supported_abi() -> String {
    #[cfg(target_os = "android")]
    {
        android_no_arg_string("supportedAbi")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| compile_time_abi().to_owned())
    }
    #[cfg(not(target_os = "android"))]
    {
        compile_time_abi().to_owned()
    }
}

/// Make and model, such as "Xiaomi 211033MI", by which a paired computer finds the settings it
/// kept for this phone.
pub fn device_model() -> String {
    #[cfg(target_os = "android")]
    let name = android_no_arg_string("deviceModel").unwrap_or_default();
    #[cfg(not(target_os = "android"))]
    let name = "Glance preview".to_owned();
    bounded_model(&name)
}

/// A name the protocol accepts: 1 to 64 characters without control characters.
fn bounded_model(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name: String = name.trim().chars().take(64).collect();
    let name = name.trim();
    if name.is_empty() {
        "Android phone"
    } else {
        name
    }
    .to_owned()
}

fn compile_time_abi() -> &'static str {
    #[cfg(target_arch = "aarch64")]
    {
        "arm64-v8a"
    }
    #[cfg(target_arch = "arm")]
    {
        "armeabi-v7a"
    }
    #[cfg(target_arch = "x86_64")]
    {
        "x86_64"
    }
    #[cfg(target_arch = "x86")]
    {
        "x86"
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "x86_64",
        target_arch = "x86"
    )))]
    {
        "unknown"
    }
}

/// Fetches a release manifest into `dest` using Android's HTTPS stack.
pub fn fetch_manifest(url: &str, dest: &Path) -> Result<(), String> {
    call_two_path_args(
        "fetchUpdateManifest",
        url,
        dest,
        "update checks need the Android app",
    )
}

/// Downloads an APK into `dest` using Android's HTTPS stack.
pub fn download_artifact(url: &str, dest: &Path) -> Result<(), String> {
    call_two_path_args(
        "downloadUpdateArtifact",
        url,
        dest,
        "update downloads need the Android app",
    )
}

/// Opens Android's package installer after checking the update's signing certificate.
pub fn install_apk(path: &Path) -> Result<(), String> {
    let path_text = path
        .to_str()
        .ok_or_else(|| "update path is not valid UTF-8".to_owned())?;
    #[cfg(target_os = "android")]
    {
        android_one_string_arg("installUpdateApk", path_text)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = path_text;
        Err("installing updates needs the Android app".to_owned())
    }
}

fn path_text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| "update path is not valid UTF-8".to_owned())
}

fn call_two_path_args(
    method: &'static str,
    url: &str,
    dest: &Path,
    desktop_error: &str,
) -> Result<(), String> {
    let dest = path_text(dest)?;
    #[cfg(target_os = "android")]
    {
        let _ = desktop_error;
        match method {
            "fetchUpdateManifest" => android_fetch_manifest(url, dest),
            "downloadUpdateArtifact" => android_download_artifact(url, dest),
            _ => Err("unknown Android update bridge method".to_owned()),
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (method, url, dest);
        Err(desktop_error.to_owned())
    }
}

#[cfg(target_os = "android")]
fn read_no_arg_string(method: &'static str) -> Result<String, String> {
    let Ok(vm) = jni::JavaVM::singleton() else {
        return Err("Java VM is not ready".to_owned());
    };
    vm.attach_current_thread(|env| -> jni::errors::Result<String> {
        let class = crate::android_bridge::activity_class_for(env)?;
        let value = match method {
            "dataDir" => env.call_static_method(
                class,
                jni::jni_str!("dataDir"),
                jni::jni_sig!("()Ljava/lang/String;"),
                &[],
            )?,
            "cacheDirPath" => env.call_static_method(
                class,
                jni::jni_str!("cacheDirPath"),
                jni::jni_sig!("()Ljava/lang/String;"),
                &[],
            )?,
            "deviceModel" => env.call_static_method(
                class,
                jni::jni_str!("deviceModel"),
                jni::jni_sig!("()Ljava/lang/String;"),
                &[],
            )?,
            _ => env.call_static_method(
                class,
                jni::jni_str!("supportedAbi"),
                jni::jni_sig!("()Ljava/lang/String;"),
                &[],
            )?,
        };
        if value.is_null() {
            return Ok(String::new());
        }
        let object = value.l()?;
        let text: jni::objects::JString = env.cast_local::<jni::objects::JString>(object)?;
        text.try_to_string(env)
    })
    .map_err(|error| format!("Android bridge failed: {error}"))
}

/// Calls a no-argument `GlanceActivity` static returning a string. The directory bridges are
/// retried briefly: the native thread can start before `GlanceActivity.onCreate` has published
/// the activity instance, and an empty path would send app data into a relative folder.
#[cfg(target_os = "android")]
fn android_no_arg_string(method: &'static str) -> Result<String, String> {
    let attempts = if matches!(method, "supportedAbi" | "deviceModel") {
        1
    } else {
        300
    };
    for attempt in 0..attempts {
        let value = read_no_arg_string(method)?;
        if !value.is_empty() || attempt + 1 == attempts {
            return Ok(value);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Ok(String::new())
}

#[cfg(target_os = "android")]
fn android_fetch_manifest(url: &str, dest: &str) -> Result<(), String> {
    let result = with_two_strings("fetchUpdateManifest", url, dest, |name, url, dest| {
        let class = crate::android_bridge::activity_class_for(name)?;
        let value = name.call_static_method(
            class,
            jni::jni_str!("fetchUpdateManifest"),
            jni::jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
            &[
                jni::objects::JValue::Object(&url),
                jni::objects::JValue::Object(&dest),
            ],
        )?;
        let object = value.l()?;
        let text: jni::objects::JString = name.cast_local::<jni::objects::JString>(object)?;
        text.try_to_string(name)
    })?;
    if result.is_empty() {
        Ok(())
    } else {
        Err(result)
    }
}

#[cfg(target_os = "android")]
fn android_download_artifact(url: &str, dest: &str) -> Result<(), String> {
    let result = with_two_strings("downloadUpdateArtifact", url, dest, |name, url, dest| {
        let class = crate::android_bridge::activity_class_for(name)?;
        let value = name.call_static_method(
            class,
            jni::jni_str!("downloadUpdateArtifact"),
            jni::jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
            &[
                jni::objects::JValue::Object(&url),
                jni::objects::JValue::Object(&dest),
            ],
        )?;
        let object = value.l()?;
        let text: jni::objects::JString = name.cast_local::<jni::objects::JString>(object)?;
        text.try_to_string(name)
    })?;
    if result.is_empty() {
        Ok(())
    } else {
        Err(result)
    }
}

#[cfg(target_os = "android")]
fn android_one_string_arg(method: &'static str, value: &str) -> Result<(), String> {
    let result = with_one_string(method, value, |env, arg| {
        let class = crate::android_bridge::activity_class_for(env)?;
        let result = match method {
            "installUpdateApk" => env.call_static_method(
                class,
                jni::jni_str!("installUpdateApk"),
                jni::jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                &[jni::objects::JValue::Object(&arg)],
            )?,
            _ => return Ok(String::new()),
        };
        let object = result.l()?;
        let text: jni::objects::JString = env.cast_local::<jni::objects::JString>(object)?;
        text.try_to_string(env)
    })?;
    if result.is_empty() {
        Ok(())
    } else {
        Err(result)
    }
}

#[cfg(target_os = "android")]
fn with_two_strings<F>(
    method: &'static str,
    first: &str,
    second: &str,
    call: F,
) -> Result<String, String>
where
    F: FnOnce(
        &mut jni::Env<'_>,
        jni::objects::JString<'_>,
        jni::objects::JString<'_>,
    ) -> jni::errors::Result<String>,
{
    let _ = method;
    let Ok(vm) = jni::JavaVM::singleton() else {
        return Err("Java VM is not ready".to_owned());
    };
    vm.attach_current_thread(|env| -> jni::errors::Result<String> {
        let first_java = env.new_string(first)?;
        let second_java = env.new_string(second)?;
        call(env, first_java, second_java)
    })
    .map_err(|error| format!("Android bridge failed: {error}"))
}

#[cfg(target_os = "android")]
fn with_one_string<F>(method: &'static str, value: &str, call: F) -> Result<String, String>
where
    F: FnOnce(&mut jni::Env<'_>, jni::objects::JString<'_>) -> jni::errors::Result<String>,
{
    let _ = method;
    let Ok(vm) = jni::JavaVM::singleton() else {
        return Err("Java VM is not ready".to_owned());
    };
    vm.attach_current_thread(|env| -> jni::errors::Result<String> {
        let arg = env.new_string(value)?;
        call(env, arg)
    })
    .map_err(|error| format!("Android bridge failed: {error}"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn desktop_bridge_reports_clear_errors_and_has_an_abi() {
        assert!(!supported_abi().is_empty());
        let path = std::env::temp_dir().join("glance-platform-test.apk");
        assert!(download_artifact("https://example.invalid/a.apk", &path).is_err());
        assert!(install_apk(&path).is_err());
    }

    #[test]
    fn model_names_fit_the_protocol() {
        assert_eq!(bounded_model(" Xiaomi 211033MI\n"), "Xiaomi 211033MI");
        assert_eq!(bounded_model(" \t"), "Android phone");
        assert_eq!(bounded_model(&"x".repeat(80)).len(), 64);
        assert_eq!(device_model(), "Glance preview");
    }
}
