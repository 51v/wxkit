//! 消息导出的目标锁、崩溃恢复和批次提交。
use super::{fingerprint, State};
use crate::platform::media_output;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Seek, SeekFrom},
    path::Path,
};
use tempfile::NamedTempFile;

#[derive(PartialEq)]
pub(super) struct Stamp {
    size: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

pub(super) fn stamp(path: &Path) -> Result<Stamp> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path)?;
    ensure!(m.is_file(), "续传目标必须是普通文件");
    Ok(Stamp {
        size: m.len(),
        modified: m.modified()?,
        #[cfg(unix)]
        identity: (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()),
    })
}

#[derive(Serialize, Deserialize)]
struct Stage {
    name: String,
    task: String,
    // 仅在待提交检查点已落盘、即将追加时记录。
    tail: Option<(u64, u64, String)>,
}

pub(super) struct Output<'a> {
    path: &'a Path,
    journal: State,
    task: String,
}

impl<'a> Output<'a> {
    pub fn open(
        root: &Path,
        data: &Path,
        path: &'a Path,
        task: String,
        no_overwrite: bool,
        reset: bool,
    ) -> Result<Self> {
        // 不同账号或自定义检查点名写同一文件时也必须串行。
        let key = hex::encode(Sha256::digest(path.as_os_str().as_encoded_bytes()));
        let journal = State::open(root, data, Path::new("export-writes"), &key)?;
        ensure!(
            !no_overwrite || !path.try_exists()?,
            "目标文件已存在，--no-overwrite 禁止覆盖"
        );
        let output = Self {
            path,
            journal,
            task,
        };
        if let Some(stage) = output.journal.read::<Stage>()? {
            ensure!(
                stage.name.starts_with(".wxkit-")
                    && stage.name.len() == 31
                    && stage.name[7..].bytes().all(|b| b.is_ascii_alphanumeric()),
                "临时文件记录无效"
            );
            let part = path.with_file_name(stage.name);
            ensure!(
                part != path && media_output(root, &part)? == part,
                "临时文件路径无效"
            );
            if part.try_exists()? {
                ensure!(part.symlink_metadata()?.is_file(), "临时文件类型无效");
                if let Some((start, end, digest)) = stage.tail.filter(|_| !reset) {
                    ensure!(
                        output.task == stage.task,
                        "存在未完成的追加批次，请按原账号和导出参数恢复"
                    );
                    output.finish_tail(&part, start, end, &digest)?;
                }
                fs::remove_file(part)?;
            }
            output.journal.clear()?;
        }
        Ok(output)
    }

    pub fn begin(&self) -> Result<NamedTempFile> {
        let parent = self.path.parent().context("导出路径缺少父目录")?;
        fs::create_dir_all(parent)?;
        let tmp = tempfile::Builder::new()
            .prefix(".wxkit-")
            .rand_bytes(24)
            .tempfile_in(parent)?;
        self.journal.save(&Stage {
            name: Self::name(&tmp)?,
            task: self.task.clone(),
            tail: None,
        })?;
        Ok(tmp)
    }

    fn name(tmp: &NamedTempFile) -> Result<String> {
        Ok(tmp
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .context("临时文件名无效")?
            .to_owned())
    }

    pub fn replace(&self, tmp: NamedTempFile, create_only: bool) -> Result<()> {
        if create_only {
            tmp.persist_noclobber(self.path)?;
        } else {
            tmp.persist(self.path)?;
        }
        self.journal.clear()
    }

    // 首批已原子替换目标。后续各批仅写新增字节，保留可用于补齐未写完批次的临时文件。
    pub fn append(&self, tmp: NamedTempFile, start: u64, end: u64, digest: &str) -> Result<()> {
        self.journal.save(&Stage {
            name: Self::name(&tmp)?,
            task: self.task.clone(),
            tail: Some((start, end, digest.to_owned())),
        })?;
        let (mut file, path) = tmp.keep()?;
        file.rewind()?;
        self.append_bytes(&mut file, start, end)?;
        drop(file);
        fs::remove_file(path)?;
        self.journal.clear()
    }

    fn append_bytes(&self, source: &mut fs::File, start: u64, end: u64) -> Result<()> {
        let mut options = fs::OpenOptions::new();
        options.append(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(
                windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
            );
        }
        let mut target = options.open(self.path)?;
        let meta = target.metadata()?;
        ensure!(meta.is_file() && meta.len() == start, "续传目标已被修改");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let named = fs::symlink_metadata(self.path)?;
            ensure!(
                meta.nlink() == 1
                    && named.is_file()
                    && named.dev() == meta.dev()
                    && named.ino() == meta.ino(),
                "续传目标不是独立的普通文件"
            );
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::FileSystem::{
                GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
                FILE_ATTRIBUTE_REPARSE_POINT,
            };
            let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
            // 仅在系统调用成功且句柄仍有效时读取初始化结果。
            let info = unsafe {
                if GetFileInformationByHandle(target.as_raw_handle(), info.as_mut_ptr()) == 0 {
                    return Err(io::Error::last_os_error().into());
                }
                info.assume_init()
            };
            ensure!(
                info.nNumberOfLinks == 1
                    && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                "续传目标不是独立的普通文件"
            );
        }
        let written = io::copy(source, &mut target)?;
        target.sync_all()?;
        ensure!(
            start + written == end && target.metadata()?.len() == end,
            "续传时文件长度发生变化"
        );
        Ok(())
    }

    fn finish_tail(&self, part: &Path, start: u64, end: u64, digest: &str) -> Result<()> {
        let mut target = fs::File::open(self.path)?;
        let size = target.metadata()?.len();
        ensure!((start..=end).contains(&size), "续传目标长度异常");
        if size == end {
            ensure!(fingerprint(self.path)?.1 == digest, "续传目标已被修改");
            return Ok(());
        }
        let mut tail = fs::File::open(part)?;
        ensure!(tail.metadata()?.len() == end - start, "未完成批次长度异常");
        let mut hash = Sha256::new();
        io::copy(&mut target, &mut hash)?;
        tail.seek(SeekFrom::Start(size - start))?;
        io::copy(&mut tail, &mut hash)?;
        ensure!(
            hex::encode(hash.finalize()) == digest,
            "续传目标或未完成批次已被修改"
        );
        drop(target);
        tail.seek(SeekFrom::Start(size - start))?;
        self.append_bytes(&mut tail, size, end)?;
        ensure!(fingerprint(self.path)?.1 == digest, "续传后校验失败");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn recover_partial_tail_and_clean_only_owned_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("src");
        fs::create_dir(&root)?;
        let data = dir.path().join("data");
        let path = media_output(&root, &dir.path().join("chat"))?;
        let unrelated = dir.path().join(".wxkit-abcdefghijklmnopqrstuvwx");
        fs::write(&unrelated, "other")?;
        let open = || Output::open(&root, &data, &path, "job".into(), false, false);
        let job = open()?;
        let mut tmp = job.begin()?;
        tmp.write_all(b"private")?;
        let (_, abandoned) = tmp.keep()?;
        drop(job);
        let job = open()?;
        assert!(!abandoned.exists());
        assert_eq!(fs::read(&unrelated)?, b"other");
        fs::write(&path, b"firstse")?;
        let mut part = job.begin()?;
        part.write_all(b"second")?;
        job.journal.save(&Stage {
            name: Output::name(&part)?,
            task: "job".into(),
            tail: Some((5, 11, hex::encode(Sha256::digest(b"firstsecond")))),
        })?;
        let (_, stage) = part.keep()?;
        drop(job);
        assert!(Output::open(&root, &data, &path, "wrong".into(), false, false).is_err());
        assert_eq!(fs::read(&path)?, b"firstse");
        fs::write(&path, b"otherse")?;
        assert!(open().is_err());
        assert_eq!(fs::read(&path)?, b"otherse");
        fs::write(&path, b"firstse")?;
        drop(open()?);
        assert_eq!(fs::read(&path)?, b"firstsecond");
        assert!(!stage.exists());
        drop(open()?);
        assert_eq!(fs::read(&path)?, b"firstsecond");
        Ok(())
    }
}
