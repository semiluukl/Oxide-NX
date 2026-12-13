//! Opt-in, per-server/player login storage and once-per-connection login handling.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{io::Write, path::PathBuf};

pub fn server_key(address: &str, username: &str) -> Result<String> {
    ensure!(
        crate::player_appearance::valid_name(username),
        "Invalid login player name"
    );
    let address = crate::servers::address(address)?;
    let (host, port) = address.rsplit_once(':').context("Missing server port")?;
    let host = if host.starts_with('[') {
        format!(
            "[{}]",
            host.trim_matches(['[', ']'])
                .parse::<std::net::Ipv6Addr>()?
        )
    } else {
        host.trim_end_matches('.').to_ascii_lowercase()
    };
    ensure!(
        !host.is_empty() && host.len() <= 255,
        "Invalid login server address"
    );
    Ok(format!(
        "{}:{}\n{}",
        host,
        port.parse::<u16>()?,
        username.to_ascii_lowercase()
    ))
}
pub fn is_login_command(message: &str) -> bool {
    message
        .split_whitespace()
        .next()
        .is_some_and(|command| command.eq_ignore_ascii_case("/login"))
}
fn validate(password: &str) -> Result<()> {
    ensure!(
        !password.is_empty()
            && !password.chars().any(char::is_control)
            && password.encode_utf16().count() <= 93,
        "Enter a password of 1-93 characters without control characters"
    );
    Ok(())
}
pub fn password_from_command(message: &str) -> Option<&str> {
    let text = message.trim();
    let split = text.find(char::is_whitespace)?;
    if !text[..split].eq_ignore_ascii_case("/login") {
        return None;
    }
    let password = text[split..].trim();
    validate(password).ok()?;
    Some(password)
}
pub fn redact(message: &str) -> String {
    let lower = message.to_ascii_lowercase();
    for (at, _) in lower.match_indices("/login") {
        let end = at + 6;
        if message[end..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
        {
            return format!("{}/login <hidden>", &message[..at]);
        }
    }
    message.into()
}

pub struct Store {
    path: PathBuf,
}
impl Store {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
    #[cfg(target_os = "horizon")]
    fn nx_recover_replace(&self) -> Result<()> {
        let previous = self.path.with_extension("json.nx-replace-old");
        if previous.try_exists()? {
            if self.path.try_exists()? {
                // The new file was installed; remove the obsolete copy.
                std::fs::remove_file(&previous)?;
            } else {
                // Replacement was interrupted before the new file was installed.
                std::fs::rename(&previous, &self.path)?;
            }
        }
        Ok(())
    }
    #[cfg(target_os = "horizon")]
    fn nx_install_file(&self, temporary: &std::path::Path) -> Result<()> {
        use std::io::ErrorKind;
        match std::fs::rename(temporary, &self.path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {},
            Err(e) => return Err(e.into()),
        }
        let previous = self.path.with_extension("json.nx-replace-old");
        std::fs::rename(&self.path, &previous).context("Could not stage old login file")?;
        if let Err(e) = std::fs::rename(temporary, &self.path) {
            // If rollback fails, the next read will retry recovery.
            let _ = std::fs::rename(&previous, &self.path);
            return Err(e).context("Could not replace login file");
        }
        std::fs::remove_file(&previous).context("Could not remove obsolete login file")?;
        Ok(())
    }
    fn read(&self) -> Result<serde_json::Value> {
        #[cfg(target_os = "horizon")]
        self.nx_recover_replace()?;
        let data = match std::fs::read(&self.path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(serde_json::json!({"version":1,"entries":{}}));
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(data.len() <= 1024 * 1024, "Saved login file is too large");
        let value: serde_json::Value =
            serde_json::from_slice(&data).context("Could not read saved logins")?;
        ensure!(
            value["version"] == 1
                && value["entries"]
                    .as_object()
                    .is_some_and(|entries| entries.len() <= 512),
            "Invalid saved login file"
        );
        Ok(value)
    }
    fn write(&self, value: &serde_json::Value) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        #[cfg(target_os = "horizon")]
        self.nx_recover_replace()?;
        // A fresh sibling avoids following a pre-existing temporary-file symlink.
        static NEXT_WRITE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        #[cfg(not(target_os = "horizon"))]
        let session_id = std::process::id() as u128;
        #[cfg(target_os = "horizon")]
        let session_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let temporary = self.path.with_extension(format!(
            "json.{}.{}.tmp",
            session_id,
            NEXT_WRITE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec_pretty(value)?)?;
            file.sync_all()?;
            drop(file);
            #[cfg(target_os = "horizon")]
            return self.nx_install_file(&temporary).context("Could not save logins");
            #[cfg(not(target_os = "horizon"))]
            std::fs::rename(&temporary, &self.path).context("Could not save logins")
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }
    fn has_password(entry: &serde_json::Value) -> bool {
        #[cfg(not(target_os = "macos"))]
        let saved = entry["secret"].is_string();
        // Old Linux keyring markers contain no password. Allow a fresh save prompt.
        #[cfg(target_os = "linux")]
        let saved = saved && entry["secret"] != STANDARD.encode(b"secret-service-v1");
        #[cfg(target_os = "macos")]
        let saved = entry["secret"] == STANDARD.encode(platform::MARKER);
        saved
    }
    fn storage_key<'a>(&self, key: &'a str) -> Result<std::borrow::Cow<'a, str>> {
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::ffi::OsStrExt;
            let path = std::path::absolute(&self.path)?;
            let directory = path.parent().context("Missing saved login directory")?;
            let file = path.file_name().context("Missing saved login file name")?;
            // Distinct Oxide data directories retain independent saved passwords.
            let path = directory.canonicalize()?.join(file);
            Ok(format!("{}\n{key}", STANDARD.encode(path.as_os_str().as_bytes())).into())
        }
        #[cfg(not(target_os = "macos"))]
        Ok(key.into())
    }
    pub fn status(&self, key: &str) -> Result<(bool, bool)> {
        let value = self.read()?;
        let entry = &value["entries"][key];
        let saved = Self::has_password(entry);
        Ok((saved, saved && entry["enabled"] == true))
    }
    pub fn save(&self, key: &str, password: Option<&str>, enabled: bool) -> Result<()> {
        let mut value = self.read()?;
        if let Some(password) = password {
            validate(password)?;
            let entries = value["entries"].as_object().unwrap();
            ensure!(
                entries.contains_key(key) || entries.len() < 512,
                "Too many saved server logins"
            );
            #[cfg(target_os = "macos")]
            if let Some(parent) = self.path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let storage_key = self.storage_key(key)?;
            let protected = platform::seal(password.as_bytes(), storage_key.as_bytes())?;
            value["entries"][key] =
                serde_json::json!({"secret":STANDARD.encode(protected),"enabled":enabled});
        } else {
            ensure!(
                Self::has_password(&value["entries"][key]),
                "Enter a password first"
            );
            value["entries"][key]["enabled"] = enabled.into();
        }
        self.write(&value)
    }
    pub fn delete(&self, key: &str) -> Result<()> {
        let mut value = self.read()?;
        if Self::has_password(&value["entries"][key]) {
            platform::remove(&self.storage_key(key)?)?;
        }
        value["entries"].as_object_mut().unwrap().remove(key);
        self.write(&value)
    }
    fn command(&self, key: &str) -> Result<Option<String>> {
        let value = self.read()?;
        let entry = &value["entries"][key];
        if entry["enabled"] != true {
            return Ok(None);
        }
        let encoded = entry["secret"]
            .as_str()
            .context("Saved login has no password")?;
        ensure!(encoded.len() <= 16384, "Invalid saved password");
        let bytes = STANDARD
            .decode(encoded)
            .context("Invalid protected password")?;
        let storage_key = self.storage_key(key)?;
        let password = String::from_utf8(platform::open(&bytes, storage_key.as_bytes())?)
            .context("Invalid saved password text")?;
        validate(&password)?;
        Ok(Some(format!("/login {password}")))
    }
}
pub struct AutoLogin {
    pub store: Store,
    key: Option<String>,
    attempted: bool,
    prompted: bool,
    pending: Option<(String, String)>,
}
impl AutoLogin {
    pub fn new(path: PathBuf) -> Self {
        Self {
            store: Store::new(path),
            key: None,
            attempted: false,
            prompted: false,
            pending: None,
        }
    }
    pub fn begin(&mut self, address: &str, username: &str) -> Result<()> {
        self.disconnect();
        self.key = Some(server_key(address, username)?);
        Ok(())
    }
    pub fn disconnect(&mut self) {
        self.key = None;
        self.attempted = false;
        self.prompted = false;
        self.pending = None;
    }
    pub fn manual(&mut self, message: &str) -> Result<bool> {
        if !is_login_command(message) {
            return Ok(false);
        }
        self.attempted = true;
        let Some(password) = password_from_command(message) else {
            return Ok(false);
        };
        let Some(key) = &self.key else {
            return Ok(false);
        };
        if self.prompted || self.store.status(key)?.0 {
            return Ok(false);
        }
        self.prompted = true;
        self.pending = Some((key.clone(), password.into()));
        Ok(true)
    }
    pub fn accept(&mut self) -> Result<()> {
        let (key, password) = self
            .pending
            .as_ref()
            .context("No login is waiting for approval")?;
        ensure!(
            self.key.as_ref() == Some(key),
            "The server connection has changed"
        );
        self.store.save(key, Some(password), true)?;
        self.pending = None;
        Ok(())
    }
    pub fn decline(&mut self) {
        self.pending = None;
    }
    pub fn on_join(&mut self) -> Result<Option<String>> {
        if self.attempted {
            return Ok(None);
        }
        self.attempted = true;
        self.key
            .as_ref()
            .map_or(Ok(None), |key| self.store.command(key))
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    #[repr(C)]
    struct Blob {
        len: u32,
        data: *mut u8,
    }
    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptProtectData(
            input: *const Blob,
            description: *const u16,
            entropy: *const Blob,
            reserved: *mut std::ffi::c_void,
            prompt: *mut std::ffi::c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
        fn CryptUnprotectData(
            input: *const Blob,
            description: *mut *mut u16,
            entropy: *const Blob,
            reserved: *mut std::ffi::c_void,
            prompt: *mut std::ffi::c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(data: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    }
    fn crypt(bytes: &[u8], key: &[u8], protect: bool) -> Result<Vec<u8>> {
        let input = Blob {
            len: bytes.len().try_into()?,
            data: bytes.as_ptr() as *mut u8,
        };
        let entropy = Blob {
            len: key.len().try_into()?,
            data: key.as_ptr() as *mut u8,
        };
        let mut output = Blob {
            len: 0,
            data: std::ptr::null_mut(),
        };
        // DPAPI uses the current Windows user, forbids UI, and binds data to the server/player key.
        let success = unsafe {
            if protect {
                CryptProtectData(
                    &input,
                    std::ptr::null(),
                    &entropy,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    1,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    std::ptr::null_mut(),
                    &entropy,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    1,
                    &mut output,
                )
            }
        };
        ensure!(
            success != 0,
            "Windows could not protect or unlock the saved password"
        );
        ensure!(
            !output.data.is_null(),
            "Windows returned an empty protected password"
        );
        let result =
            unsafe { std::slice::from_raw_parts(output.data, output.len as usize).to_vec() };
        unsafe {
            std::ptr::write_bytes(output.data, 0, output.len as usize);
            LocalFree(output.data.cast());
        }
        Ok(result)
    }
    pub fn seal(bytes: &[u8], key: &[u8]) -> Result<Vec<u8>> {
        crypt(bytes, key, true)
    }
    pub fn open(bytes: &[u8], key: &[u8]) -> Result<Vec<u8>> {
        crypt(bytes, key, false)
    }
    pub fn remove(_key: &str) -> Result<()> {
        Ok(())
    }
}
#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    const PREFIX: &[u8] = b"linux-file-v1\0";

    // File permissions protect this local storage; Base64 is only an encoding.
    pub fn seal(bytes: &[u8], _key: &[u8]) -> Result<Vec<u8>> {
        Ok([PREFIX, bytes].concat())
    }
    pub fn open(bytes: &[u8], _key: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            bytes != b"secret-service-v1",
            "Save this server password again in Auto Login settings to replace the old keyring entry"
        );
        Ok(bytes
            .strip_prefix(PREFIX)
            .context("Saved password belongs to another storage format")?
            .to_vec())
    }
    pub fn remove(_key: &str) -> Result<()> {
        Ok(())
    }
}
#[cfg(target_os = "macos")]
#[path = "auto_login/keychain.rs"]
mod platform;

// Oxide-NX opt-in SD storage. This is reversible encoding, not encryption.
#[cfg(any(target_os = "horizon", test))]
mod horizon_storage {
    use super::*;
    const PREFIX: &[u8] = b"horizon-sd-file-v1\0";

    pub fn seal(bytes: &[u8], _key: &[u8]) -> Result<Vec<u8>> {
        Ok([PREFIX, bytes].concat())
    }
    pub fn open(bytes: &[u8], _key: &[u8]) -> Result<Vec<u8>> {
        Ok(bytes.strip_prefix(PREFIX)
            .context("Saved password belongs to another storage format")?
            .to_vec())
    }
    pub fn remove(_key: &str) -> Result<()> {
        Ok(())
    }

    #[cfg(test)]
    #[test]
    fn sd_format_round_trip() -> Result<()> {
        let bytes = seal(b"synthetic-test-secret", b"example.test:25565\nplayer")?;
        assert_eq!(open(&bytes, b"example.test:25565\nplayer")?, b"synthetic-test-secret");
        assert!(open(b"linux-file-v1\0synthetic-test-secret", b"test").is_err());
        assert!(open(b"invalid", b"test").is_err());
        remove("test")?;
        Ok(())
    }
}
#[cfg(target_os = "horizon")]
use horizon_storage as platform;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos", target_os = "horizon")))]
mod platform {
    use super::*;
    pub fn seal(_bytes: &[u8], _key: &[u8]) -> Result<Vec<u8>> {
        anyhow::bail!("Secure login storage is unavailable on this platform")
    }
    pub fn open(_bytes: &[u8], _key: &[u8]) -> Result<Vec<u8>> {
        anyhow::bail!("Secure login storage is unavailable on this platform")
    }
    pub fn remove(_key: &str) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
