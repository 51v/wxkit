use super::{changes, query, ContactBook, Databases, Message, Query};
use crate::{
    core::paths::now,
    domain::{
        image_dat, message_attachment as attachment, state::State, write_export,
        write_export_with_policy,
    },
    platform::media_output,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

#[derive(clap::Args)]
pub struct Options {
    /// 导出本地图片到同名资源目录
    #[arg(long)]
    pub with_media: bool,
    /// 解密本地 V2 图片的密钥，也可用 WXKIT_IMAGE_AES_KEY
    #[arg(long, requires = "with_media", allow_hyphen_values = true)]
    aes_key: Option<String>,
    /// 图片 XOR 密钥（两位十六进制）
    #[arg(long, requires = "with_media")]
    xor_key: Option<String>,
    /// 目标文件已存在时拒绝写入
    #[arg(long)]
    no_overwrite: bool,
    /// 按检查点增量导出，仅支持 md、jsonl 和 txt
    #[arg(long)]
    pub incremental: bool,
    /// 增量检查点名称，默认按会话、格式和输出路径生成
    #[arg(long, requires = "incremental")]
    state: Option<String>,
    /// 将增量结果追加到目标文件，需配合 --incremental
    #[arg(long)]
    append: bool,
    /// 忽略旧检查点并重建增量导出文件
    #[arg(long, requires = "incremental")]
    reset_checkpoint: bool,
}

impl Options {
    pub(crate) fn validate(&self, format: &str) -> Result<()> {
        ensure!(
            format != "html" || !(self.incremental || self.append),
            "HTML 为完整单文件文档，不支持局部增量覆盖，请改用全量 HTML 导出或用 jsonl/md/txt 做增量导出"
        );
        ensure!(
            !self.append || self.incremental,
            "--append 需要 --incremental"
        );
        ensure!(
            !self.with_media || matches!(format, "html" | "md"),
            "--with-media 仅支持 html 或 md"
        );
        Ok(())
    }
}

fn fingerprint(path: &Path) -> Result<(u64, String)> {
    let mut file = fs::File::open(path)?;
    ensure!(file.metadata()?.is_file(), "导出目标必须为普通文件");
    let mut hash = Sha256::new();
    let size = io::copy(&mut file, &mut hash)?;
    Ok((size, hex::encode(hash.finalize())))
}

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    source_root: PathBuf,
    chat_username: String,
    format: String,
    out_path: PathBuf,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    since: Option<i64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    until: Option<i64>,
    file_size: u64,
    file_sha256: String,
    position: super::Progress,
    exported_total: usize,
    updated_at: u64,
}

#[test]
fn checkpoints_require_explicit_time_bounds() {
    let mut value = json!({
        "source_root":"demo","chat_username":"demo","format":"jsonl","out_path":"archive",
        "file_size":0,"file_sha256":"","position":super::Progress::default(),
        "exported_total":0,"updated_at":0
    });
    assert!(serde_json::from_value::<Checkpoint>(value.clone()).is_err());
    value["since"] = Value::Null;
    value["until"] = Value::Null;
    assert!(serde_json::from_value::<Checkpoint>(value).is_ok());
}

pub struct Job<'a> {
    pub offset: time::UtcOffset,
    pub data: &'a Path,
    pub chat: &'a str,
    pub out: &'a Path,
    pub format: &'a str,
    pub options: &'a Options,
}

impl Job<'_> {
    pub fn run(&self, dbs: &Databases<'_>, book: &ContactBook, q: &Query<'_>) -> Result<Value> {
        let Self {
            offset,
            data,
            chat,
            out,
            format,
            options: o,
        } = *self;
        let path = media_output(dbs.root, out)?;
        ensure!(
            !o.no_overwrite || !path.try_exists()?,
            "目标文件已存在，--no-overwrite 禁止覆盖"
        );
        let username = q.chat.context("导出需要指定会话")?;
        let source_root = dbs.root.canonicalize()?;
        let mut total = 0;
        let mut append = false;
        let mut create_only = o.no_overwrite;
        let mut positions = BTreeMap::new();
        let state = if o.incremental {
            let key = o.state.clone().unwrap_or_else(|| {
                format!(
                    "{:x}",
                    Sha256::digest(format!("{username}\0{format}\0{}", path.display()))
                )
            });
            let state = State::open(
                dbs.root,
                data,
                &Path::new("export-checkpoints").join(dbs.wxid),
                &key,
            )?;
            if !o.reset_checkpoint {
                ensure!(
                    o.append || !path.try_exists()?,
                    "增量目标已存在，请使用 --append、新输出路径或 --reset-checkpoint"
                );
                if let Some(c) = state
                    .read::<Checkpoint>()
                    .context("检查点已过期或损坏，请用 --reset-checkpoint 重建")?
                {
                    ensure!(
                        c.source_root == source_root
                            && c.chat_username == username
                            && c.format == format
                            && c.out_path == path,
                        "检查点的数据源、会话、格式或输出路径不一致，请用 --reset-checkpoint 重建"
                    );
                    ensure!(
                        (c.since, c.until) == (q.since, q.until),
                        "检查点的 since 或 until 不一致，请用 --reset-checkpoint 重建"
                    );
                    ensure!(
                        fingerprint(&path)
                            .context("目标文件缺失或不可读，请用 --reset-checkpoint 重建")?
                            == (c.file_size, c.file_sha256),
                        "目标文件已被修改，请用 --reset-checkpoint 重建"
                    );
                    append = o.append && c.file_size > 0;
                    total = c.exported_total;
                    positions.insert(c.chat_username, c.position);
                } else if path.try_exists()? {
                    ensure!(
                        path.metadata()?.len()==0,
                        "无检查点且目标文件非空，请换新路径、移除旧文件或用 --reset-checkpoint 重建"
                    );
                } else {
                    create_only = true;
                }
            }
            Some(state)
        } else {
            None
        };
        let mut copies = false;
        let (rows, skipped) = if o.incremental {
            let batch = changes(dbs, book, q, &[username.to_owned()], &positions)?;
            copies = !batch.copies.is_empty();
            super::Changes::finish(batch.copies, &mut positions);
            (batch.rows, vec![])
        } else {
            let result = query(dbs, book, q)?;
            (result.messages, result.skipped_shards)
        };
        let partial = !skipped.is_empty();
        ensure!(
            !partial || !path.try_exists()?,
            "部分消息分片不可用，拒绝用不完整导出覆盖已有文件"
        );
        let mut degraded = vec![];
        let mut images = vec![None; rows.len()];
        let (mut missing_file, mut missing_key, mut db_unavailable, mut decode_errors) =
            (0usize, 0usize, 0usize, 0usize);
        if o.with_media && !rows.is_empty() {
            let keys = image_dat::Keys::resolve(
                dbs.root,
                data,
                Some(dbs.wxid),
                o.aes_key.as_deref(),
                o.xor_key.as_deref(),
            )?;
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .context("导出文件名无效")?;
            let dir = format!("{stem}_assets");
            let assets = media_output(dbs.root, &path.with_file_name(&dir))?;
            let encoded: String = url::form_urlencoded::byte_serialize(dir.as_bytes()).collect();
            for (m, src) in rows
                .iter()
                .zip(&mut images)
                .filter(|(m, _)| matches!(m.msg_type, "image" | "video" | "voice"))
            {
                match export_media(dbs, m, &keys, &assets)? {
                    Media::Exported(name, thumb) => {
                        if thumb {
                            degraded.push(json!({"local_id":m.local_id,"server_id":m.server_id,"degraded_to_thumb":true}));
                        }
                        *src = Some(format!("{}/{name}", encoded.replace('+', "%20")))
                    }
                    Media::MissingFile => missing_file += 1,
                    Media::MissingKey => missing_key += 1,
                    Media::Unavailable => db_unavailable += 1,
                    Media::DecodeError => decode_errors += 1,
                }
            }
        }
        let missing = missing_file + missing_key + db_unavailable + decode_errors;
        let media = images.iter().flatten().count();
        let updated = o.incremental && (!rows.is_empty() || o.reset_checkpoint || copies);
        if !rows.is_empty() || !o.incremental || o.reset_checkpoint {
            write_export_with_policy(dbs.root, &path, create_only || partial, |file| {
                let mut w = BufWriter::new(file);
                if format == "html" {
                    html(&mut w, chat, &rows, &images, media, missing, offset)?;
                } else {
                    if append {
                        ensure!(path.is_file(), "追加目标必须为普通文件");
                        let mut old = fs::File::open(&path)?;
                        io::copy(&mut old, &mut w)?;
                        old.seek(SeekFrom::End(-1))?;
                        let mut end = [0];
                        old.read_exact(&mut end)?;
                        if end[0] != b'\n' {
                            writeln!(w)?;
                        }
                    }
                    if format == "md" && !append {
                        writeln!(w, "# {chat}\n")?;
                    }
                    for (m, src) in rows.iter().zip(images) {
                        let when = OffsetDateTime::from_unix_timestamp(m.create_time)
                            .ok()
                            .and_then(|t| t.checked_to_offset(offset))
                            .and_then(|t| t.format(&Rfc3339).ok())
                            .unwrap_or_else(|| m.create_time.to_string());
                        if format == "jsonl" {
                            let mut row = serde_json::to_value(m)?;
                            row["timestamp"] = json!(when);
                            serde_json::to_writer(&mut w, &row)?;
                            writeln!(w)?;
                        } else {
                            let sender = m.sender_name.as_deref().unwrap_or("未知发送者");
                            if format == "txt" {
                                writeln!(w, "[{when}] {sender}\n{}\n", m.content)?;
                            } else {
                                writeln!(w, "## {when} · {sender}\n\n{}\n", m.content)?;
                            }
                            if let (Some(src), "md") = (src, format) {
                                let label = match m.msg_type {
                                    "video" => "[视频]",
                                    "voice" => "[语音]",
                                    _ => "![图片]",
                                };
                                writeln!(w, "{label}({src})\n")?;
                            }
                            if let Some(raw) = &m.raw {
                                writeln!(w, "原文\n")?;
                                for line in raw.lines() {
                                    writeln!(w, "    {line}")?;
                                }
                                writeln!(w)?;
                            }
                        }
                    }
                }
                w.flush()?;
                w.get_ref().sync_all()?;
                Ok(())
            })?;
        }
        if let Some(state) = state.filter(|_| updated) {
            let (file_size, file_sha256) = fingerprint(&path)?;
            let mut position = positions.remove(username).unwrap_or_default();
            for row in &rows {
                position.advance(row);
            }
            state.save(&Checkpoint {
                source_root,
                chat_username: username.to_owned(),
                format: format.to_owned(),
                out_path: path,
                since: q.since,
                until: q.until,
                file_size,
                file_sha256,
                position,
                exported_total: total + rows.len(),
                updated_at: now(),
            })?;
        }
        Ok(
            json!({"out":out,"count":rows.len(),"exported":rows.len(),"incremental":o.incremental,"incremental_mode":o.incremental.then_some("append_only"),"degraded_media_count":degraded.len(),"degraded_media":degraded,"degraded_to_thumb":!degraded.is_empty(),"checkpoint_updated":updated,"exported_total":total+rows.len(),"media_exported":media,"media_missing":missing,"media_missing_file":missing_file,"media_missing_key":missing_key,"media_db_unavailable":db_unavailable,"media_decode_errors":decode_errors,"skipped_shards":skipped}),
        )
    }
}

enum Media {
    Exported(String, bool),
    MissingFile,
    MissingKey,
    Unavailable,
    DecodeError,
}

fn export_media(
    dbs: &Databases<'_>,
    m: &Message,
    keys: &image_dat::Keys,
    assets: &Path,
) -> Result<Media> {
    let account = dbs.root.join(dbs.wxid);
    let target = attachment::Target {
        chat_username: &m.chat_username,
        local_id: m.local_id,
        server_id: m.server_id,
        create_time: m.create_time,
        msg_type: m.msg_type,
    };
    let report = attachment::locate(dbs, &account, attachment::Target { ..target })?;
    if let Some(payload) = &report.database_payload {
        let bytes = attachment::voice_bytes(dbs, &target, payload)?;
        let (ext, data) = match crate::domain::voice::format(&bytes) {
            "silk_wechat" => ("silk", &bytes[1..]),
            "unknown" => ("bin", &bytes[..]),
            ext => (ext, &bytes[..]),
        };
        fs::create_dir_all(assets)?;
        let name = format!("{:x}.{ext}", Sha256::digest(data));
        let path = assets.join(&name);
        ensure!(media_output(dbs.root, &path)? == path, "语音路径无效");
        write_export(dbs.root, &path, |w| Ok(w.write_all(data)?))?;
        return Ok(Media::Exported(name, false));
    }
    if report.status == attachment::Status::Unavailable {
        return Ok(Media::Unavailable);
    }
    let mut failure = Media::MissingFile;
    for item in &report.files {
        if m.msg_type == "video" {
            if item.role != "original" {
                continue;
            }
            fs::create_dir_all(assets)?;
            let temp = tempfile::tempdir_in(assets)?;
            let copy = attachment::export_file(
                dbs.root,
                &account,
                &report,
                &item.relative_path,
                &temp.path().join("video"),
                None,
            )?;
            let (_, digest) = fingerprint(&copy.path)?;
            let name = format!("{digest}.mp4");
            let path = assets.join(&name);
            ensure!(media_output(dbs.root, &path)? == path, "视频路径无效");
            if !path.exists() || fingerprint(&path)?.1 != digest {
                fs::rename(copy.path, path)?;
            }
            return Ok(Media::Exported(name, false));
        }
        fs::create_dir_all(assets)?;
        let temp = tempfile::tempdir_in(assets)?;
        let copy = match attachment::export_file(
            dbs.root,
            &account,
            &report,
            &item.relative_path,
            &temp.path().join("image"),
            Some(keys),
        ) {
            Ok(copy) => copy,
            Err(e) => {
                if e.is::<image_dat::MissingKey>() {
                    failure = Media::MissingKey;
                } else if let Some(io) = e.downcast_ref::<io::Error>() {
                    if io.kind() != io::ErrorKind::NotFound {
                        return Err(e);
                    }
                } else if !matches!(failure, Media::MissingKey) {
                    failure = Media::DecodeError;
                }
                continue;
            }
        };
        let ext = copy.decrypted.context("图片格式未知")?.image_type;
        let bytes = image_dat::read_image(&fs::File::open(copy.path)?)?;
        let name = format!("{:x}.{ext}", Sha256::digest(&bytes));
        let target = assets.join(&name);
        ensure!(
            media_output(dbs.root, &target)? == target,
            "图片目标路径无效"
        );
        write_export(dbs.root, &target, |f| Ok(f.write_all(&bytes)?))?;
        return Ok(Media::Exported(name, item.role.ends_with("thumbnail")));
    }
    Ok(failure)
}

pub(crate) fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn html(
    w: &mut impl Write,
    chat: &str,
    rows: &[Message],
    images: &[Option<String>],
    media: usize,
    missing: usize,
    offset: time::UtcOffset,
) -> Result<()> {
    let senders: BTreeMap<_, _> = rows
        .iter()
        .map(|m| {
            (
                m.sender_username.as_deref().unwrap_or(""),
                m.sender_name.as_deref().unwrap_or("未知发送者"),
            )
        })
        .collect();
    let title = escape(chat);
    write!(
        w,
        r#"<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{title}</title>"#
    )?;
    w.write_all(include_str!("chat_style.html").as_bytes())?;
    write!(
        w,
        r#"<header><h1>{title}</h1><p>{} 条消息 · {} 位发送者 · 媒体 {media} 项 · 缺失 {missing} 项 · {offset}</p>
    <nav><input id="search" type="search" aria-label="搜索消息" placeholder="搜索消息"><select aria-label="发送者" id="sender"><option>全部发送者</option>"#,
        rows.len(),
        senders.len()
    )?;
    for (id, name) in &senders {
        write!(
            w,
            r#"<option value="{}">{}</option>"#,
            escape(id),
            escape(name)
        )?;
    }
    write!(w, "</select></nav></header><main>")?;
    let mut last = None;
    for (m, src) in rows.iter().zip(images) {
        let (day, clock) = OffsetDateTime::from_unix_timestamp(m.create_time)
            .ok()
            .and_then(|t| t.checked_to_offset(offset))
            .map(|t| {
                (
                    t.date().to_string(),
                    format!("{:02}:{:02}:{:02}", t.hour(), t.minute(), t.second()),
                )
            })
            .unwrap_or_else(|| ("未知日期".to_owned(), m.create_time.to_string()));
        if last.as_ref() != Some(&day) {
            if last.is_some() {
                write!(w, "</section>")?;
            }
            write!(w, "<section><h2>{day}</h2>")?;
            last = Some(day);
        }
        let id = m.sender_username.as_deref().unwrap_or("");
        let name = senders[id];
        let side = m.sender_role;
        let label = if m.is_revoke() { "撤回" } else { m.label };
        write!(
            w,
            r#"<article class="{side}" data-sender="{}"><b>{}</b><div><small>{} · {clock} · {label}</small><div class="bubble">{}"#,
            escape(id),
            escape(&name.chars().next().unwrap_or('?').to_string()),
            escape(name),
            escape(&m.content)
        )?;
        if let Some(src) = src {
            let src = escape(src);
            match m.msg_type {
                "video" => write!(
                    w,
                    r#"<video controls preload="none" src="{src}"></video><a href="{src}">视频</a>"#
                )?,
                "voice" => {
                    if !src.ends_with(".silk") && !src.ends_with(".bin") {
                        write!(w, r#"<audio controls preload="none" src="{src}"></audio>"#)?;
                    }
                    write!(w, r#"<a href="{src}">语音文件</a>"#)?;
                }
                _ => write!(w, r#"<img src="{src}" alt="图片" loading="lazy">"#)?,
            }
        }
        if let Some(raw) = &m.raw {
            write!(
                w,
                "<details><summary>原文</summary>{}</details>",
                escape(raw)
            )?;
        }
        write!(w, "</div></div></article>")?;
    }
    if last.is_some() {
        write!(w, "</section>")?;
    }
    write!(w, "</main></body></html>")?;
    Ok(())
}

#[test]
fn escapes_text_and_attributes() {
    assert_eq!(escape("<'\"&>"), "&lt;&#39;&quot;&amp;&gt;");
}
