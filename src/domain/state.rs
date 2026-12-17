use crate::core::paths::{lock_file, lock_with_timeout, private_subdir, write_private};
use anyhow::{ensure, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub struct State {
    path: PathBuf,
    _lock: fs::File,
}

impl State {
    pub fn open(root: &Path, data: &Path, relative: &Path, name: &str) -> Result<Self> {
        Self::open_timed(root, data, relative, name, None)
    }
    pub fn open_timed(
        root: &Path,
        data: &Path,
        relative: &Path,
        name: &str,
        timeout: Option<std::time::Duration>,
    ) -> Result<Self> {
        ensure!(
            !name.is_empty()
                && name.len() <= 200
                && !matches!(name, "." | "..")
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')),
            "状态名称无效"
        );
        let dir = private_subdir(root, data, relative)?;
        let filename = format!("{name}.lock");
        let lock = match timeout {
            None => lock_file(&dir, filename.as_ref())?,
            Some(limit) => lock_with_timeout(&dir, filename.as_ref(), limit)?,
        };
        let path = dir.join(format!("{name}.json"));
        match path.symlink_metadata() {
            Ok(m) => ensure!(m.is_file(), "状态文件路径无效"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        Ok(Self { path, _lock: lock })
    }
    pub fn read<T: DeserializeOwned>(&self) -> Result<Option<T>> {
        if !self.path.try_exists()? {
            return Ok(None);
        }
        Ok(Some(serde_json::from_slice(&fs::read(&self.path)?)?))
    }
    pub fn clear(&self) -> Result<()> {
        if self.path.try_exists()? {
            fs::remove_file(&self.path)?;
        }
        Ok(())
    }

    pub fn save(&self, value: &impl Serialize) -> Result<()> {
        write_private(&self.path, &serde_json::to_vec(value)?)
    }

    /// 两份状态均持有独占锁，直接提交已写好的检查点。
    pub fn publish_to(&self, destination: &Self) -> Result<()> {
        fs::rename(&self.path, &destination.path)?;
        Ok(())
    }
}

#[test]
fn state_lock_timeout() -> Result<()> {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("source");
    let data = dir.path().join("data");
    fs::create_dir(&root)?;
    let sub = Path::new("watch-checkpoints/test");
    let guard = State::open(&root, &data, sub, "demo")?;
    let start = Instant::now();
    let open = || State::open_timed(&root, &data, sub, "demo", Some(Duration::from_millis(30)));
    assert!(open().err().unwrap().to_string().contains("超时"));
    assert!(start.elapsed() < Duration::from_secs(1));
    drop(guard);
    open()?;
    Ok(())
}

#[cfg(all(test, unix))]
#[test]
fn private_checkpoint() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("source");
    fs::create_dir(&root)?;
    let data = dir.path().join("data");
    let sub = Path::new("watch-checkpoints/test");
    let state = State::open(&root, &data, sub, "default")?;
    state.save(&42)?;
    assert_eq!(state.path.metadata()?.permissions().mode() & 0o777, 0o600);
    assert_eq!(
        data.join(sub).metadata()?.permissions().mode() & 0o777,
        0o700
    );
    assert!(State::open(&root, &root, sub, "test").is_err());
    assert!(State::open(&root, &data, sub, "../other").is_err());
    Ok(())
}
