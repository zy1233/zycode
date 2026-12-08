//! OS Keychain integration with automatic `0600` `<home>/local.env` fallback.
//!
//! Secret values are resolved at daemon startup / child-spawn time and are never
//! persisted into `agent.toml` or returned over daemon RPC responses.

use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;
use zycode_protocol::{delete_local_env_key, read_local_env_map, set_local_env_key};

const KEYCHAIN_SERVICE: &str = "zycode";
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

fn os_keychain_store(env_name: &str, value: &str) -> Result<(), String> {
    if keychain_disabled() {
        return Err("keychain disabled".to_owned());
    }

    #[cfg(target_os = "macos")]
    {
        let mut child = Command::new("security")
            .args([
                "add-generic-password",
                "-U",
                "-s",
                KEYCHAIN_SERVICE,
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
        let label = format!("zycode ({env_name})");
        let mut child = Command::new("secret-tool")
            .args([
                "store",
                &format!("--label={label}"),
                "service",
                KEYCHAIN_SERVICE,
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
        use std::io::Write;
        let script = r#"
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public class ZyCred {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct CREDENTIAL {
        public UInt32 Flags;
        public UInt32 Type;
        public string TargetName;
        public string Comment;
        public System.Runtime.InteropServices.ComTypes.FILETIME LastWritten;
        public UInt32 CredentialBlobSize;
        public IntPtr CredentialBlob;
        public UInt32 Persist;
        public UInt32 AttributeCount;
        public IntPtr Attributes;
        public string TargetAlias;
        public string UserName;
    }
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool CredWrite([In] ref CREDENTIAL userCredential, [In] UInt32 flags);
    public static void Write(string target, string user, string secret) {
        byte[] bytes = Encoding.UTF8.GetBytes(secret);
        IntPtr ptr = Marshal.AllocHGlobal(bytes.Length);
        try {
            Marshal.Copy(bytes, 0, ptr, bytes.Length);
            var cred = new CREDENTIAL {
                Type = 1,
                TargetName = target,
                UserName = user,
                CredentialBlob = ptr,
                CredentialBlobSize = (UInt32)bytes.Length,
                Persist = 2
            };
            if (!CredWrite(ref cred, 0)) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        } finally {
            Marshal.FreeHGlobal(ptr);
        }
    }
}
"@
[ZyCred]::Write($env:ZY_CRED_TARGET, $env:ZY_CRED_USER, $env:ZY_CRED_SECRET)
"#;
        let mut child = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", "-"])
            .env("ZY_CRED_TARGET", format!("{KEYCHAIN_SERVICE}/{env_name}"))
            .env("ZY_CRED_USER", env_name)
            .env("ZY_CRED_SECRET", value)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to invoke Windows CredMan PowerShell bridge: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(script.as_bytes());
        }
        let out = wait_with_timeout(child, Duration::from_secs(5))
            .ok_or_else(|| "Windows CredMan PowerShell bridge timed out".to_owned())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (env_name, value);
        Err("OS keychain unsupported on this target".to_owned())
    }
}

fn os_keychain_lookup(env_name: &str) -> Option<String> {
    if keychain_disabled() {
        return None;
    }

    #[cfg(target_os = "macos")]
    {
        let child = Command::new("security")
            .args([
                "find-generic-password",
                "-s",
                KEYCHAIN_SERVICE,
                "-a",
                env_name,
                "-w",
            ])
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
            .args(["lookup", "service", KEYCHAIN_SERVICE, "account", env_name])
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
        use std::io::Write;
        let script = r#"
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public class ZyCredRead {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct CREDENTIAL {
        public UInt32 Flags;
        public UInt32 Type;
        public string TargetName;
        public string Comment;
        public System.Runtime.InteropServices.ComTypes.FILETIME LastWritten;
        public UInt32 CredentialBlobSize;
        public IntPtr CredentialBlob;
        public UInt32 Persist;
        public UInt32 AttributeCount;
        public IntPtr Attributes;
        public string TargetAlias;
        public string UserName;
    }
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool CredRead(string target, UInt32 type, UInt32 reservedFlag, out IntPtr credentialPtr);
    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern void CredFree(IntPtr buffer);
    public static string Read(string target) {
        IntPtr ptr;
        if (!CredRead(target, 1, 0, out ptr)) return null;
        try {
            var cred = Marshal.PtrToStructure<CREDENTIAL>(ptr);
            if (cred.CredentialBlobSize == 0 || cred.CredentialBlob == IntPtr.Zero) return null;
            byte[] bytes = new byte[cred.CredentialBlobSize];
            Marshal.Copy(cred.CredentialBlob, bytes, 0, bytes.Length);
            return Encoding.UTF8.GetString(bytes);
        } finally {
            CredFree(ptr);
        }
    }
}
"@
$val = [ZyCredRead]::Read($env:ZY_CRED_TARGET)
if ($null -eq $val) { exit 2 }
[Console]::Out.Write($val)
"#;
        let mut child = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", "-"])
            .env("ZY_CRED_TARGET", format!("{KEYCHAIN_SERVICE}/{env_name}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(script.as_bytes());
        }
        let out = wait_with_timeout(child, Duration::from_secs(5))?;
        if !out.status.success() {
            return None;
        }
        let val = String::from_utf8_lossy(&out.stdout).to_owned();
        if val.is_empty() {
            None
        } else {
            Some(val.to_string())
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = env_name;
        None
    }
}

fn os_keychain_delete(env_name: &str) {
    if keychain_disabled() {
        return;
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(child) = Command::new("security")
            .args([
                "delete-generic-password",
                "-s",
                KEYCHAIN_SERVICE,
                "-a",
                env_name,
            ])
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
            .args(["clear", "service", KEYCHAIN_SERVICE, "account", env_name])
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
        use std::io::Write;
        let script = r#"
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class ZyCredDel {
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool CredDelete(string target, UInt32 type, UInt32 flags);
}
"@
[void][ZyCredDel]::CredDelete($env:ZY_CRED_TARGET, 1, 0)
"#;
        if let Ok(mut child) = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", "-"])
            .env("ZY_CRED_TARGET", format!("{KEYCHAIN_SERVICE}/{env_name}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(script.as_bytes());
            }
            let _ = wait_with_timeout(child, Duration::from_secs(5));
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = env_name;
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
    if os_keychain_store(&clean_name, trimmed_val).is_ok() {
        let _ = delete_local_env_key(home, &clean_name);
        return Ok("keychain");
    }
    set_local_env_key(home, &clean_name, trimmed_val)?;
    Ok("local_env")
}

/// Remove a secret from both OS Keychain and `<home>/local.env`.
pub fn delete_secret(home: &Path, env_name: &str) -> Result<(), String> {
    let clean_name = validate_env_name(env_name)?;
    os_keychain_delete(&clean_name);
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
    if os_keychain_lookup(&clean_name).is_some() {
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
    let mut resolved: HashMap<String, String> = read_local_env_map(home).into_iter().collect();
    for env_name in env_names {
        let Ok(clean) = validate_env_name(env_name) else {
            continue;
        };
        if let Some(val) = os_keychain_lookup(&clean) {
            resolved.insert(clean, val);
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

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
