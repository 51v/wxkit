use super::{
    accounts::{wal_metadata, Db, HEADER},
    keystore::StoredKey,
    paths::{lock_file, outside_source, private_subdir, suffixed, write_private},
    sqlcipher::{decrypt_db_bytes, verify_db_key},
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Serialize, Deserialize, PartialEq)]
pub(crate) struct Stamp {
    source: PathBuf,
    source_size: u64,
    source_mtime: u128,
    wal_size: Option<u64>,
    wal_mtime: Option<u128>,
    salt_hex: Option<String>,
}

impl Stamp {
    pub(crate) fn read(db: &Db) -> Result<Self> {
        let ns = |m: &Metadata| -> Result<u128> {
            Ok(m.modified()?.duration_since(UNIX_EPOCH)?.as_nanos())
        };
        let mut source = File::open(&db.abs_path)?;
        let m = source.metadata()?;
        anyhow::ensure!(m.len() >= 4096, "数据库不足一页，无法确认完整性");
        let mut header = [0; 16];
        source.read_exact(&mut header)?;
        let wal = wal_metadata(&db.abs_path)?;
        Ok(Self {
            source: db.abs_path.clone(),
            source_size: m.len(),
            source_mtime: ns(&m)?,
            wal_size: wal.as_ref().map(Metadata::len),
            wal_mtime: wal.as_ref().map(ns).transpose()?,
            salt_hex: (&header != HEADER).then(|| hex::encode(header)),
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Sidecar {
    stamp: Stamp,
    snapshot_size: u64,
}

pub struct Snapshot {
    pub path: PathBuf,
    _lock: Option<File>,
}

const READ_ONLY: &str = "缓存目录不可写且无最新快照，请恢复缓存目录的写权限";

#[derive(Debug)]
pub(crate) struct SourceChanged;

impl std::fmt::Display for SourceChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("读取期间源库或 WAL 持续变化，请重试")
    }
}

impl std::error::Error for SourceChanged {}

fn unwritable(error: &anyhow::Error) -> bool {
    error.downcast_ref::<io::Error>().is_some_and(|e| {
        matches!(
            e.kind(),
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
        )
    })
}

// 在 private_subdir 尝试 chmod 前识别只读目录。无锁路径也必须拒绝符号链接。
fn snapshot_lock(
    source: &Path,
    cache: &Path,
    relative: &Path,
    path: &Path,
) -> Result<Option<File>> {
    ensure!(
        relative
            .components()
            .all(|c| matches!(c, Component::Normal(_))),
        "缓存路径无效"
    );
    let mut readonly = false;
    let parent = cache.join(relative);
    for dir in parent.ancestors().take_while(|d| d.starts_with(cache)) {
        match dir.symlink_metadata() {
            Ok(m) => {
                ensure!(m.is_dir(), "私有目录路径无效");
                readonly |= m.permissions().readonly();
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    if readonly {
        return Ok(None);
    }
    let lock = private_subdir(source, cache, relative)
        .and_then(|parent| lock_file(&parent, suffixed(path, ".lock").file_name().unwrap()));
    match lock {
        Err(e) if unwritable(&e) => Ok(None),
        result => result.map(Some),
    }
}

pub fn snapshot(
    source: &Path,
    cache: &Path,
    wxid: &str,
    db: &Db,
    stored: Option<&StoredKey>,
) -> Result<Snapshot> {
    let relative = Path::new("decrypted").join(wxid).join(&db.rel_path);
    let path = cache.join(&relative);
    outside_source(source, &path)?;
    let lock = snapshot_lock(
        source,
        cache,
        relative.parent().context("缓存路径无效")?,
        &path,
    )?;
    let sidecar = suffixed(&path, ".meta.json");
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(25 * attempt));
        }
        let before = Stamp::read(db)?;
        let material = match &before.salt_hex {
            Some(salt) => {
                let s = stored
                    .filter(|s| &s.salt_hex == salt)
                    .context("密钥缺失或已失效")?;
                Some((s.bytes()?, s.mode))
            }
            None => None,
        };
        let meta = sidecar
            .symlink_metadata()
            .ok()
            .filter(|m| m.is_file())
            .and_then(|_| fs::read(&sidecar).ok())
            .and_then(|v| serde_json::from_slice::<Sidecar>(&v).ok());
        let fresh = meta.is_some_and(|meta| {
            meta.stamp == before
                && path
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == meta.snapshot_size)
        });
        if fresh || lock.is_none() {
            if let Some((key, mode)) = &material {
                ensure!(
                    verify_db_key(&db.abs_path, key, *mode)? == Some(*mode),
                    "密钥已失效"
                );
            }
            if Stamp::read(db)? != before {
                continue;
            }
            ensure!(fresh, READ_ONLY);
            return Ok(Snapshot { path, _lock: lock });
        }
        let capture = || -> Result<_> {
            let bytes = fs::read(&db.abs_path)?;
            let wal = if before.wal_size.is_some() {
                fs::read(suffixed(&db.abs_path, "-wal"))?
            } else {
                vec![]
            };
            Ok((bytes, wal))
        };
        let result = capture();
        // 只在复制期间要求源库稳定。之后的写入不会改变已经捕获的字节，
        // 下次读取仍会用原始时间戳判定缓存是否过期。
        if Stamp::read(db)? != before {
            continue;
        }
        let (source_bytes, wal) = result?;
        let bytes = decrypt_db_bytes(&source_bytes, &wal, material.as_ref().map(|(k, m)| (k, *m)))?;
        drop((source_bytes, wal));
        // 先撤下旧标记，进程在两次替换之间退出时，下次会重建。
        match fs::remove_file(&sidecar) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        write_private(&path, &bytes)?;
        let meta = Sidecar {
            stamp: before,
            snapshot_size: bytes.len() as u64,
        };
        write_private(&sidecar, &serde_json::to_vec(&meta)?)?;
        return Ok(Snapshot { path, _lock: lock });
    }
    bail!(SourceChanged)
}

pub fn export(source: &Path, snapshot: &Snapshot, out: &Path) -> Result<()> {
    let path = outside_source(source, out)?;
    let parent = path.parent().context("导出路径缺少父目录")?;
    // 有热日志的现有目标不能仅替换主文件。
    for suffix in ["-wal", "-shm", "-journal"] {
        ensure!(
            !suffixed(&path, suffix).try_exists()?,
            "导出目标存在 SQLite 日志文件"
        );
    }
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    io::copy(&mut File::open(&snapshot.path)?, &mut temp)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}
