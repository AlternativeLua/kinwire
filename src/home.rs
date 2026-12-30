use anyhow::{Context, Result, bail};
use iroh::SecretKey;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Home(PathBuf);

impl Home {
    pub fn find() -> Result<Self> {
        let path = match std::env::var_os("KINWIRE_HOME") {
            Some(path) => PathBuf::from(path),
            None => std::env::home_dir().context("no home directory")?.join(".kinwire"),
        };
        Self::at(path)
    }

    pub fn at(path: PathBuf) -> Result<Self> {
        if !path.exists() {
            DirBuilder::new().recursive(true).mode(0o700).create(&path)?;
        }
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_dir() {
            bail!("{} is not a folder", path.display());
        }
        if meta.uid() != rustix::process::getuid().as_raw() {
            bail!("{} belongs to another user", path.display());
        }
        if meta.mode() & 0o077 != 0 {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn socket(&self) -> PathBuf {
        self.0.join("daemon.sock")
    }

    pub fn database(&self) -> PathBuf {
        self.0.join("kinwire.db")
    }

    /// There while the person has stopped kinwire on purpose.
    pub fn stopped(&self) -> PathBuf {
        self.0.join("stopped")
    }

    /// The status line that Claude Code had before Kinwire took its place.
    pub fn status_line(&self, account: &str) -> PathBuf {
        self.0.join(if account.is_empty() { "statusline.json".into() } else { format!("statusline-{account}.json") })
    }

    pub fn log(&self) -> PathBuf {
        self.0.join("daemon.log")
    }

    pub fn lock(&self) -> Result<fs::File> {
        let file = private().create(true).truncate(false).write(true).open(self.0.join("daemon.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(_) => bail!("kinwire is already running for {}", self.0.display()),
        }
    }

    pub fn key(&self) -> Result<SecretKey> {
        let path = self.0.join("device.key");
        if path.exists() {
            if fs::metadata(&path)?.mode() & 0o077 != 0 {
                bail!("{} can be read by others; run: chmod 600 on it", path.display());
            }
            let bytes: [u8; 32] = fs::read(&path)?.try_into().ok().context("device.key is damaged")?;
            return Ok(SecretKey::from_bytes(&bytes));
        }
        let key = SecretKey::generate();
        let mut file = private().create_new(true).write(true).open(&path)?;
        file.write_all(&key.to_bytes())?;
        file.sync_all()?;
        Ok(key)
    }
}

pub fn private() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.mode(0o600);
    options
}
