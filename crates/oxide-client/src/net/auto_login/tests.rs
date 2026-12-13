use super::*;
#[test]
fn scope_parsing_and_redaction() -> Result<()> {
    assert_eq!(
        server_key("Example.COM.", "Player")?,
        server_key("example.com:25565", "player")?
    );
    assert_ne!(
        server_key("example.com", "Player")?,
        server_key("example.com:25566", "Player")?
    );
    assert_ne!(
        server_key("example.com", "Player")?,
        server_key("another.net", "Player")?
    );
    assert_ne!(
        server_key("example.com", "Player")?,
        server_key("example.com", "Other")?
    );
    assert_eq!(
        server_key("[0:0:0:0:0:0:0:1]", "Player")?,
        server_key("[::1]:25565", "Player")?
    );
    assert_eq!(
        password_from_command(" /LOGIN  example-password "),
        Some("example-password")
    );
    for command in [
        "/login",
        "/register secret",
        "/loginfoo secret",
        "/login bad\nsecret",
    ] {
        assert!(password_from_command(command).is_none());
    }
    assert_eq!(
        redact("Server echo: /LOGIN example"),
        "Server echo: /login <hidden>"
    );
    Ok(())
}
#[test]
fn declining_never_saves_password() -> Result<()> {
    let path =
        std::env::temp_dir().join(format!("oxide-login-consent-{}.json", std::process::id()));
    let mut manager = AutoLogin::new(path.clone());
    manager.begin("example.test", "Player")?;
    assert!(
        manager.on_join()?.is_none(),
        "joining without a saved login must not send anything"
    );
    assert!(manager.manual("/login sample-password")?);
    assert!(!path.exists());
    manager.decline();
    assert!(manager.pending.is_none());
    assert!(!manager.manual("/login sample-password")?);
    manager.begin("example.test", "Player")?;
    assert!(manager.manual("/login sample-password")?);
    manager.begin("other.test", "Player")?;
    assert!(manager.accept().is_err());
    assert!(!path.exists());
    Ok(())
}
#[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "horizon"))]
#[cfg_attr(target_os = "macos", ignore = "requires an unlocked macOS Keychain")]
#[cfg_attr(target_os = "horizon", ignore = "requires writable test temp directory on Horizon")]
#[test]
fn login_needs_consent_and_sends_once() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "oxide-login-protected-{}-{unique}.json",
        std::process::id()
    ));
    let mut manager = AutoLogin::new(path.clone());
    manager.begin("example.test", "Player")?;
    assert!(manager.manual("/login synthetic-test-secret")?);
    assert!(!path.exists());
    manager.accept()?;
    assert!(!std::fs::read_to_string(&path)?.contains("synthetic-test-secret"));
    assert!(
        manager.on_join()?.is_none(),
        "manual login already happened this connection"
    );
    let mut manager = AutoLogin::new(path.clone());
    manager.begin("example.test:25565", "Player")?;
    assert_eq!(
        manager.on_join()?.as_deref(),
        Some("/login synthetic-test-secret")
    );
    assert!(manager.on_join()?.is_none());
    manager.begin("example.test:25566", "Player")?;
    assert!(manager.on_join()?.is_none());
    manager.begin("example.test", "Other")?;
    assert!(manager.on_join()?.is_none());
    let key = server_key("example.test", "Player")?;
    manager.store.save(&key, None, false)?;
    manager.begin("example.test", "Player")?;
    assert!(manager.on_join()?.is_none());
    manager
        .store
        .save(&key, Some("replacement-synthetic-secret"), true)?;
    manager.begin("example.test", "Player")?;
    assert_eq!(
        manager.on_join()?.as_deref(),
        Some("/login replacement-synthetic-secret")
    );
    manager.store.delete(&key)?;
    assert_eq!(manager.store.status(&key)?, (false, false));
    #[cfg(target_os = "macos")]
    {
        let account = manager.store.storage_key(&key)?;
        let error = platform::open(platform::MARKER, account.as_bytes()).unwrap_err();
        assert!(error.to_string().contains("missing from macOS Keychain"));
    }
    std::fs::remove_file(path)?;
    #[cfg(windows)]
    let sealed = platform::seal(b"sample", b"server-a")?;
    #[cfg(windows)]
    assert!(
        platform::open(&sealed, b"server-b").is_err(),
        "the protected blob is bound to its server/player scope"
    );
    Ok(())
}
#[cfg(target_os = "linux")]
#[test]
fn disk_storage_is_private() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let directory = std::env::temp_dir().join(format!("oxide-login-disk-{}", std::process::id()));
    std::fs::create_dir_all(&directory)?;
    let path = directory.join("login-passwords.json");
    let store = Store::new(path.clone());
    let key = server_key("example.test", "Player")?;
    store.write(&serde_json::json!({
        "version": 1,
        "entries": { &key: {"secret": STANDARD.encode(b"secret-service-v1"), "enabled": true} }
    }))?;
    assert_eq!(store.status(&key)?, (false, false));
    assert!(store.command(&key).is_err());
    assert!(store.save(&key, None, true).is_err());
    let mut manager = AutoLogin::new(path.clone());
    manager.begin("example.test", "Player")?;
    assert!(manager.manual("/login disk-only-password")?);
    manager.accept()?;
    assert_eq!(store.status(&key)?, (true, true));
    assert_eq!(
        std::fs::metadata(&path)?.permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        Store::new(path.clone()).command(&key)?.as_deref(),
        Some("/login disk-only-password")
    );
    // Replacing a previously broad-permission file restores owner-only access.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
    store.save(&key, Some("replacement"), true)?;
    assert_eq!(
        std::fs::metadata(&path)?.permissions().mode() & 0o777,
        0o600
    );
    assert!(platform::open(b"unrecognized-format", key.as_bytes()).is_err());
    // Removing an old marker must not need the old keyring either.
    store.write(&serde_json::json!({
        "version": 1,
        "entries": { &key: {"secret": STANDARD.encode(b"secret-service-v1"), "enabled": true} }
    }))?;
    store.delete(&key)?;
    assert_eq!(store.status(&key)?, (false, false));
    assert_eq!(std::fs::read_dir(&directory)?.count(), 1);
    std::fs::remove_dir_all(directory)?;
    Ok(())
}
