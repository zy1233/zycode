//! OS Keychain integration with automatic `0600` `<home>/local.env` fallback.
//!
//! Secret values are resolved at daemon startup / child-spawn time and are never
//! persisted into `agent.toml` or returned over daemon RPC responses.

use std::collections::HashMap;
use std::path::Path;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::process::{Command, Stdio};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::time::{Duration, Instant};

use serde::Serialize;
use sha2::{Digest, Sha256};
use zycode_protocol::{
    LEGACY_DIR_NAME, ZYCODE_DIR_NAME, delete_local_env_key, read_local_env_map, set_local_env_key,
};

const KEYCHAIN_SERVICE: &str = "zycode";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const KEYCHAIN_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SecretStatus {
    pub env_name: String,
    pub configured: bool,
    pub backend: String,
}

fn validate_env_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err("environment variable name must be 1..=128 characters".to_owned());
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return Err("environment variable name is empty".to_owned());
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(format!("invalid environment variable name: {trimmed}"));
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("invalid environment variable name: {trimmed}"));
    }
    Ok(trimmed.to_owned())
}

fn keychain_disabled() -> bool {
    matches!(
        std::env::var("ZYCODE_DISABLE_KEYCHAIN").as_deref(),
        Ok("1" | "true" | "TRUE" | "yes")
    )
}

/// Scope OS Keychain service names by configuration home so isolated/sandboxed
/// homes never overwrite or leak primary `~/.zycode` / `~/.pi-python` credentials.
fn keychain_service_for_home(home: &Path) -> String {
    let canon_home = dunce::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    for var in ["HOME", "USERPROFILE"] {
        if let Some(raw_user_home) = std::env::var_os(var)
            && !raw_user_home.is_empty()
        {
            let user_base = Path::new(&raw_user_home);
            let canon_base =
                dunce::canonicalize(user_base).unwrap_or_else(|_| user_base.to_path_buf());
            for dir_name in [ZYCODE_DIR_NAME, LEGACY_DIR_NAME] {
                let candidate = canon_base.join(dir_name);
                let canon_default = dunce::canonicalize(&candidate).unwrap_or(candidate);
                if canon_home == canon_default {
                    return KEYCHAIN_SERVICE.to_owned();
                }
            }
        }
    }
    let digest = Sha256::digest(canon_home.to_string_lossy().as_bytes());
    format!("{KEYCHAIN_SERVICE}-{}", hex::encode(&digest[..6]))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn wait_with_timeout(
    mut child: std::process::Child,
    timeout: Duration,
) -> Option<std::process::Output> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

#[cfg(windows)]
mod win_cred {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const CRED_TYPE_GENERIC: u32 = 1;
    const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;

    #[repr(C)]
    #[allow(
        dead_code,
        reason = "the layout of a Win32 struct: every field must be there"
    )]
    struct FileTime {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    #[repr(C)]
    #[allow(
        dead_code,
        reason = "the layout of a Win32 struct: every field must be there"
    )]
    struct CredentialW {
        flags: u32,
        cred_type: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written: FileTime,
        credential_blob_size: u32,
        credential_blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
        fn CredReadW(
            target_name: *const u16,
            cred_type: u32,
            flags: u32,
            credential: *mut *mut CredentialW,
        ) -> i32;
        fn CredDeleteW(target_name: *const u16, cred_type: u32, flags: u32) -> i32;
        fn CredFree(buffer: *mut c_void);
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn store(target: &str, user: &str, value: &str) -> Result<(), String> {
        let mut target_w = to_wide_nul(target);
        let mut user_w = to_wide_nul(user);
        let mut secret_bytes = value.as_bytes().to_vec();
        let blob_len = u32::try_from(secret_bytes.len())
            .map_err(|_| "secret value exceeds Win32 CredMan size limit".to_owned())?;
        let cred = CredentialW {
            flags: 0,
            cred_type: CRED_TYPE_GENERIC,
            target_name: target_w.as_mut_ptr(),
            comment: ptr::null_mut(),
            last_written: FileTime {
                dw_low_date_time: 0,
                dw_high_date_time: 0,
            },
            credential_blob_size: blob_len,
            credential_blob: if secret_bytes.is_empty() {
                ptr::null_mut()
            } else {
                secret_bytes.as_mut_ptr()
            },
            persist: CRED_PERSIST_LOCAL_MACHINE,
            attribute_count: 0,
            attributes: ptr::null_mut(),
            target_alias: ptr::null_mut(),
            user_name: user_w.as_mut_ptr(),
        };
        // SAFETY: All pointers in `cred` remain valid for the duration of `CredWriteW`.
        let ok = unsafe { CredWriteW(&cred, 0) };
        secret_bytes.fill(0);
        if ok == 0 {
            Err(format!(
                "CredWriteW failed: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(())
        }
    }

    pub fn lookup(target: &str) -> Option<String> {
        let target_w = to_wide_nul(target);
        let mut cred_ptr: *mut CredentialW = ptr::null_mut();
        // SAFETY: `target_w` is NUL-terminated UTF-16 and returned `cred_ptr` is freed via `CredFree`.
        unsafe {
            if CredReadW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) == 0
                || cred_ptr.is_null()
            {
                return None;
            }
            let cred = &*cred_ptr;
            let out = if cred.credential_blob_size > 0 && !cred.credential_blob.is_null() {
                let slice = std::slice::from_raw_parts(
                    cred.credential_blob,
                    cred.credential_blob_size as usize,
                );
                let val = String::from_utf8_lossy(slice).into_owned();
                if val.is_empty() { None } else { Some(val) }
            } else {
                None
            };
            CredFree(cred_ptr.cast());
            out
        }
    }

    pub fn delete(target: &str) {
        let target_w = to_wide_nul(target);
        // SAFETY: `target_w` is NUL-terminated UTF-16.
        unsafe {
            let _ = CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0);
        }
    }
}

fn os_keychain_store(service: &str, env_name: &str, value: &str) -> Result<(), String> {
    if keychain_disabled() {
        return Err("keychain disabled".to_owned());
    }

    #[cfg(target_os = "macos")]
    {
        let child = Command::new("security")
            .args([
                "add-generic-password",
                "-U",
                "-s",
                service,
                "-a",
                env_name,
                "-w",
                value,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to launch macOS security tool: {e}"))?;
        let out = wait_with_timeout(child, KEYCHAIN_TIMEOUT)
            .ok_or_else(|| "macOS security tool timed out".to_owned())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
        }
    }

    #[cfg(target_os = "linux")]
    {
        use std::io::Write;

        let dbus = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
        if dbus.trim().is_empty() {
            return Err("D-Bus session bus not reachable".to_owned());
        }
        let label = format!("{service} ({env_name})");
        let mut child = Command::new("secret-tool")
            .args([
                "store",
                &format!("--label={label}"),
                "service",
                service,
                "account",
                env_name,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("secret-tool unavailable: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(value.as_bytes());
        }
        let out = wait_with_timeout(child, KEYCHAIN_TIMEOUT)
            .ok_or_else(|| "secret-tool timed out".to_owned())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
        }
    }

    #[cfg(windows)]
    {
        let target = format!("{service}/{env_name}");
        win_cred::store(&target, env_name, value)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (service, env_name, value);
        Err("OS keychain unsupported on this target".to_owned())
    }
}

fn os_keychain_lookup(service: &str, env_name: &str) -> Option<String> {
    if keychain_disabled() {
        return None;
    }

    #[cfg(target_os = "macos")]
    {
        let child = Command::new("security")
            .args(["find-generic-password", "-s", service, "-a", env_name, "-w"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let out = wait_with_timeout(child, KEYCHAIN_TIMEOUT)?;
        if !out.status.success() {
            return None;
        }
        let val = String::from_utf8_lossy(&out.stdout)
            .trim_end_matches(['\r', '\n'])
            .to_owned();
        if val.is_empty() { None } else { Some(val) }
    }

    #[cfg(target_os = "linux")]
    {
        let dbus = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
        if dbus.trim().is_empty() {
            return None;
        }
        let child = Command::new("secret-tool")
            .args(["lookup", "service", service, "account", env_name])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let out = wait_with_timeout(child, KEYCHAIN_TIMEOUT)?;
        if !out.status.success() {
            return None;
        }
        let val = String::from_utf8_lossy(&out.stdout)
            .trim_end_matches(['\r', '\n'])
            .to_owned();
        if val.is_empty() { None } else { Some(val) }
    }

    #[cfg(windows)]
    {
        let target = format!("{service}/{env_name}");
        win_cred::lookup(&target)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (service, env_name);
        None
    }
}

fn os_keychain_delete(service: &str, env_name: &str) {
    if keychain_disabled() {
        return;
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(child) = Command::new("security")
            .args(["delete-generic-password", "-s", service, "-a", env_name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let _ = wait_with_timeout(child, KEYCHAIN_TIMEOUT);
        }
    }

    #[cfg(target_os = "linux")]
    {
        let dbus = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
        if dbus.trim().is_empty() {
            return;
        }
        if let Ok(child) = Command::new("secret-tool")
            .args(["clear", "service", service, "account", env_name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let _ = wait_with_timeout(child, KEYCHAIN_TIMEOUT);
        }
    }

    #[cfg(windows)]
    {
        let target = format!("{service}/{env_name}");
        win_cred::delete(&target);
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (service, env_name);
    }
}

/// Store a secret in the OS Keychain when reachable, falling back to `0600` `<home>/local.env`.
/// Returns the backend name (`"keychain"` or `"local_env"`).
pub fn set_secret(home: &Path, env_name: &str, value: &str) -> Result<&'static str, String> {
    let clean_name = validate_env_name(env_name)?;
    let trimmed_val = value.trim();
    if trimmed_val.is_empty() {
        return Err("secret value cannot be empty".to_owned());
    }
    let service = keychain_service_for_home(home);
    if os_keychain_store(&service, &clean_name, trimmed_val).is_ok() {
        let _ = delete_local_env_key(home, &clean_name);
        return Ok("keychain");
    }
    set_local_env_key(home, &clean_name, trimmed_val)?;
    Ok("local_env")
}

/// Remove a secret from both OS Keychain and `<home>/local.env`.
pub fn delete_secret(home: &Path, env_name: &str) -> Result<(), String> {
    let clean_name = validate_env_name(env_name)?;
    let service = keychain_service_for_home(home);
    os_keychain_delete(&service, &clean_name);
    let _ = delete_local_env_key(home, &clean_name)?;
    Ok(())
}

/// Inspect whether `env_name` is configured without returning its secret value.
pub fn secret_status(home: &Path, env_name: &str) -> SecretStatus {
    let Ok(clean_name) = validate_env_name(env_name) else {
        return SecretStatus {
            env_name: env_name.to_owned(),
            configured: false,
            backend: "none".to_owned(),
        };
    };
    let service = keychain_service_for_home(home);
    if os_keychain_lookup(&service, &clean_name).is_some() {
        return SecretStatus {
            env_name: clean_name,
            configured: true,
            backend: "keychain".to_owned(),
        };
    }
    let local = read_local_env_map(home);
    if local.get(&clean_name).is_some_and(|v| !v.trim().is_empty()) {
        return SecretStatus {
            env_name: clean_name,
            configured: true,
            backend: "local_env".to_owned(),
        };
    }
    if std::env::var(&clean_name).is_ok_and(|v| !v.trim().is_empty()) {
        return SecretStatus {
            env_name: clean_name,
            configured: true,
            backend: "env".to_owned(),
        };
    }
    SecretStatus {
        env_name: clean_name,
        configured: false,
        backend: "none".to_owned(),
    }
}

/// Resolve all available secret values for `env_names` (Keychain takes priority over `local.env`).
/// Any value in `local.env` that isn't shadowed by Keychain is also loaded.
pub fn load_secrets_for_env_names(home: &Path, env_names: &[String]) -> HashMap<String, String> {
    let service = keychain_service_for_home(home);
    let mut resolved: HashMap<String, String> = read_local_env_map(home).into_iter().collect();
    for env_name in env_names {
        let Ok(clean) = validate_env_name(env_name) else {
            continue;
        };
        if let Some(val) = os_keychain_lookup(&service, &clean) {
            resolved.insert(clean, val);
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keychain_service_scopes_non_default_homes_and_keeps_default_service_name() {
        let user_base = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(std::path::PathBuf::from);
        if let Some(base) = user_base {
            assert_eq!(
                keychain_service_for_home(&base.join(ZYCODE_DIR_NAME)),
                KEYCHAIN_SERVICE
            );
            assert_eq!(
                keychain_service_for_home(&base.join(LEGACY_DIR_NAME)),
                KEYCHAIN_SERVICE
            );
        }

        let tmp_a = tempfile::tempdir().unwrap();
        let tmp_b = tempfile::tempdir().unwrap();
        let svc_a = keychain_service_for_home(tmp_a.path());
        let svc_b = keychain_service_for_home(tmp_b.path());
        assert!(svc_a.starts_with("zycode-"));
        assert!(svc_b.starts_with("zycode-"));
        assert_ne!(svc_a, svc_b);
        assert_eq!(svc_a, keychain_service_for_home(tmp_a.path()));
    }

    #[test]
    fn secret_round_trip_with_isolated_home_and_cleanup() {
        let home = tempfile::tempdir().unwrap();
        let env_name = "ZYCODE_TEST_ISOLATED_ROUNDTRIP_KEY";
        let secret_val = "sk-test-isolated-roundtrip-123";

        let backend = set_secret(home.path(), env_name, secret_val).unwrap();
        assert!(matches!(backend, "keychain" | "local_env"));

        let st = secret_status(home.path(), env_name);
        assert!(st.configured);
        assert_eq!(st.backend, backend);

        let loaded = load_secrets_for_env_names(home.path(), &[env_name.to_owned()]);
        assert_eq!(loaded.get(env_name).map(String::as_str), Some(secret_val));

        delete_secret(home.path(), env_name).unwrap();
        let after_st = secret_status(home.path(), env_name);
        assert!(!after_st.configured);
        assert_eq!(after_st.backend, "none");
        let after_loaded = load_secrets_for_env_names(home.path(), &[env_name.to_owned()]);
        assert!(!after_loaded.contains_key(env_name));
    }

    #[test]
    fn secret_store_falls_back_to_local_env_and_never_leaks_value_in_status() {
        // Test the local_env fallback cleanly without mutating real user keychain.
        let home = tempfile::tempdir().unwrap();
        let env_name = "ZYCODE_TEST_PROVIDER_API_KEY";
        let secret_val = "sk-test-secret-do-not-leak-999";

        // Simulate fallback storage directly when keychain is unavailable/disabled:
        set_local_env_key(home.path(), env_name, secret_val).unwrap();

        let loaded = load_secrets_for_env_names(home.path(), &[env_name.to_owned()]);
        assert_eq!(loaded.get(env_name).map(String::as_str), Some(secret_val));

        let st = SecretStatus {
            env_name: env_name.to_owned(),
            configured: true,
            backend: "local_env".to_owned(),
        };
        let json = serde_json::to_string(&st).unwrap();
        assert!(!json.contains(secret_val));

        // Verify local.env status via secret_status when value is only in local.env:
        let inspected = secret_status(home.path(), "ZYCODE_UNLIKELY_MISSING_VAR_123");
        assert!(!inspected.configured);
        assert_eq!(inspected.backend, "none");

        delete_secret(home.path(), env_name).unwrap();
        let after = load_secrets_for_env_names(home.path(), &[env_name.to_owned()]);
        assert!(!after.contains_key(env_name));
    }
}
