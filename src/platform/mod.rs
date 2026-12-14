use std::path::{Path, PathBuf};
use std::time::Duration;

mod volume;
pub use volume::volume_available_bytes;

// kvcomm 也可能位于账号根目录外，不能把这些只读来源当作导出目录。
pub fn media_output(root: &Path, path: &Path) -> anyhow::Result<PathBuf> {
    use crate::core::paths::outside_source;
    let target = outside_source(root, path)?;
    if let Some(parent) = root.parent() {
        outside_source(&parent.join("app_data"), &target)?;
    }
    anyhow::ensure!(
        !target
            .ancestors()
            .any(|p| p.file_name().is_some_and(|name| {
                ["xwechat_files", "kvcomm"]
                    .iter()
                    .any(|s| name.eq_ignore_ascii_case(s))
            })),
        "目标路径位于微信数据目录内"
    );
    Ok(target)
}

fn nearby_kvcomm(data_root: &Path) -> Vec<PathBuf> {
    fn collect(dir: &Path, depth: usize, dirs: &mut Vec<PathBuf>) {
        if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return;
        }
        if dir.file_name().is_some_and(|n| n == "kvcomm") {
            dirs.push(dir.to_owned());
        } else if depth > 0 {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    collect(&entry.path(), depth - 1, dirs);
                }
            }
        }
    }
    let mut dirs = Vec::new();
    if let Some(parent) = data_root.parent() {
        collect(&parent.join("app_data"), 4, &mut dirs);
    }
    #[cfg(not(target_os = "macos"))]
    for base in data_root.ancestors().take(2) {
        for rel in ["kvcomm", "net/kvcomm", "ilink/kvcomm"] {
            dirs.push(base.join(rel));
        }
    }
    dirs
}

pub struct CaptureOptions<'a> {
    pub wechat_bin: &'a Path,
    pub wxid: &'a str,
    #[cfg_attr(windows, allow(dead_code))]
    pub no_interactive: bool,
    pub timeout: Duration,
    pub log_file: &'a Path,
}

pub struct CaptureSummary {
    pub captured: usize,
    pub timed_out: bool,
    pub log_file: PathBuf,
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
