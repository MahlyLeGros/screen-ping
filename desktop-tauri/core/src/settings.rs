//! Persistent settings, ported from desktop/main/store.ts.

use aes_gcm::{aead::{Aead, AeadCore, OsRng}, Aes256Gcm, KeyInit, Nonce};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::io::{self, ErrorKind};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

pub const PRODUCTION_SERVER_URL: &str = "https://screenping.xyz";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub access_token: Option<String>,
    /// Sealed with the platform `SecretBox` (DPAPI on Windows).
    pub refresh_token: Option<String>,
    pub server_url: String,
    pub paused: bool,
    /// 0..=1, applied to pings in the overlay.
    pub receive_volume: f64,
    pub online: bool,
    pub overlay_display_id: Option<u32>,
    pub saved_username: Option<String>,
    pub remember_login: bool,
    pub launch_at_login: bool,
    pub launch_at_login_defaulted: bool,
    pub always_on_top: bool,
    pub compact: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            access_token: None,
            refresh_token: None,
            server_url: PRODUCTION_SERVER_URL.to_string(),
            paused: false,
            receive_volume: 1.0,
            online: true,
            overlay_display_id: None,
            saved_username: None,
            remember_login: true,
            launch_at_login: true,
            launch_at_login_defaulted: false,
            always_on_top: false,
            compact: false,
        }
    }
}

/// Encrypts secrets at rest (refresh token). Windows uses DPAPI.
pub trait SecretBox: Send + Sync {
    fn seal(&self, plain: &str) -> Result<String, String>;
    fn open(&self, sealed: &str) -> Result<String, String>;
}

/// No encryption. Only for tests and non-Windows dev builds.
pub struct PlainSecretBox;
impl SecretBox for PlainSecretBox {
    fn seal(&self, plain: &str) -> Result<String, String> {
        Ok(plain.to_string())
    }
    fn open(&self, sealed: &str) -> Result<String, String> {
        Ok(sealed.to_string())
    }
}

/// The settings hold the login token: readable by the current user only.
/// (Windows: the token itself is sealed with DPAPI, and %APPDATA% is per user.)
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
        // `mode` only applies on creation: fix a file left by an older build.
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(bytes)
    }
    #[cfg(not(unix))]
    std::fs::write(path, bytes)
}

#[derive(Clone)]
pub struct SettingsStore {
    inner: Arc<Mutex<Settings>>,
    path: Option<Arc<PathBuf>>,
    secrets: Arc<dyn SecretBox>,
    file_cipher: Option<Arc<Aes256Gcm>>,
}

impl SettingsStore {
    /// Load from `path` (or defaults when missing/corrupt).
    pub fn load(path: PathBuf, secrets: Arc<dyn SecretBox>) -> Self {
        let settings = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
            .unwrap_or_default();
        let store = Self {
            inner: Arc::new(Mutex::new(settings)),
            path: Some(Arc::new(path)),
            secrets,
            file_cipher: None,
        };
        store.apply_launch_at_login_default();
        store
    }

    /// Protect both tokens and the rest of the session with a platform-held key.
    /// Migrate legacy JSON before any other writes. Never reset unreadable data.
    pub fn load_encrypted(path: PathBuf, key: [u8; 32]) -> io::Result<Self> {
        let cipher = Aes256Gcm::new(&key.into());
        let invalid = || io::Error::new(ErrorKind::InvalidData, "Cannot decrypt settings");
        let (settings, migrate) = match std::fs::read_to_string(&path) {
            Ok(data) => match data.strip_prefix("sp-v1:") {
                Some(encoded) => {
                    let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
                    if bytes.len() < 12 {
                        return Err(invalid());
                    }
                    let (nonce, ciphertext) = bytes.split_at(12);
                    let plain = cipher.decrypt(Nonce::from_slice(nonce), ciphertext)
                        .map_err(|_| invalid())?;
                    (serde_json::from_slice(&plain)?, false)
                }
                None => (serde_json::from_str(&data)?, true),
            },
            Err(e) if e.kind() == ErrorKind::NotFound => (Settings::default(), false),
            Err(e) => return Err(e),
        };
        let store = Self {
            inner: Arc::new(Mutex::new(settings)),
            path: Some(Arc::new(path)),
            secrets: Arc::new(PlainSecretBox),
            file_cipher: Some(Arc::new(cipher)),
        };
        if migrate {
            store.save(&store.get())?;
        }
        store.apply_launch_at_login_default();
        Ok(store)
    }

    pub fn in_memory(settings: Settings, secrets: Arc<dyn SecretBox>) -> Self {
        Self { inner: Arc::new(Mutex::new(settings)), path: None, secrets, file_cipher: None }
    }

    fn lock(&self) -> MutexGuard<'_, Settings> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self) -> Settings {
        self.lock().clone()
    }

    /// Mutate and persist.
    pub fn update<R>(&self, f: impl FnOnce(&mut Settings) -> R) -> R {
        // Serialize writes so concurrent updates cannot share the same temp file.
        let mut s = self.lock();
        let r = f(&mut s);
        if let Err(e) = self.save(&s) {
            log::warn!("Could not save settings: {e}");
        }
        r
    }

    fn save(&self, s: &Settings) -> io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut bytes = serde_json::to_vec_pretty(s)?;
        if let Some(cipher) = &self.file_cipher {
            let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
            let ciphertext = cipher.encrypt(&nonce, bytes.as_slice())
                .map_err(|_| io::Error::other("Cannot encrypt settings"))?;
            let mut payload = nonce.to_vec();
            payload.extend(ciphertext);
            bytes = format!("sp-v1:{}", STANDARD.encode(payload)).into_bytes();
        }
        let tmp = path.with_extension("json.tmp");
        write_private(&tmp, &bytes)?;
        std::fs::rename(tmp, path.as_ref())
    }

    /// Same one-time flip as store.ts `applyLaunchAtLoginDefault`.
    fn apply_launch_at_login_default(&self) {
        if self.get().launch_at_login_defaulted {
            return;
        }
        self.update(|s| {
            s.launch_at_login = true;
            s.launch_at_login_defaulted = true;
        });
    }

    pub fn server_url(&self) -> String {
        self.lock().server_url.trim().trim_end_matches('/').to_string()
    }

    pub fn access_token(&self) -> Option<String> {
        self.lock().access_token.clone()
    }

    pub fn set_refresh_token(&self, value: Option<&str>) -> Result<(), String> {
        let sealed = match value {
            Some(v) if !v.is_empty() => Some(self.secrets.seal(v)?),
            _ => None,
        };
        self.update(|s| s.refresh_token = sealed);
        Ok(())
    }

    pub fn refresh_token(&self) -> Option<String> {
        let sealed = self.lock().refresh_token.clone()?;
        match self.secrets.open(&sealed) {
            Ok(v) => Some(v),
            Err(_) => {
                self.update(|s| s.refresh_token = None);
                None
            }
        }
    }

    pub fn clear_session_tokens(&self) {
        self.update(|s| {
            s.access_token = None;
            s.refresh_token = None;
        });
    }
}

#[test]
fn encrypted_settings_migrate_and_preserve_session() {
    let path = std::env::temp_dir().join(format!("{}.json", uuid::Uuid::new_v4()));
    std::fs::write(&path, r#"{"accessToken":"access-secret","refreshToken":"refresh-secret","paused":true}"#).unwrap();
    let store = SettingsStore::load_encrypted(path.clone(), [1; 32]).unwrap();
    let first = std::fs::read_to_string(&path).unwrap();
    assert!(first.starts_with("sp-v1:") && !first.contains("secret"));
    store.update(|_| ());
    let second = std::fs::read_to_string(&path).unwrap();
    assert_ne!(first, second);
    assert!(SettingsStore::load_encrypted(path.clone(), [2; 32]).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), second);
    let restored = SettingsStore::load_encrypted(path.clone(), [1; 32]).unwrap();
    assert_eq!(restored.access_token().as_deref(), Some("access-secret"));
    assert_eq!(restored.refresh_token().as_deref(), Some("refresh-secret"));
    assert!(restored.get().paused);
    restored.clear_session_tokens();
    let logged_out = SettingsStore::load_encrypted(path.clone(), [1; 32]).unwrap();
    assert!(logged_out.access_token().is_none() && logged_out.refresh_token().is_none());
    std::fs::remove_file(path).unwrap();
}
