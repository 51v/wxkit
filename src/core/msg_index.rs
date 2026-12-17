use super::{
    accounts::{Db, Scope},
    cache::Stamp,
    paths,
};
use crate::domain::{contact::ContactBook, message, Databases};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::fmt::Write as _;
use std::time::Duration;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(clap::Subcommand)]
pub enum Command {
    /// 查看本账号索引状态与分片变化
    Status,
    /// 建立索引或增量同步变化的消息分片
    Build {
        /// 重新索引全部消息分片
        #[arg(long)]
        rebuild: bool,
        /// 同时建立全文索引
        #[arg(long)]
        with_fts: bool,
    },
    /// 删除本账号的本地消息索引
    Clear,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS shards(
 rel_path TEXT PRIMARY KEY, size_bytes INTEGER, mtime_secs INTEGER,
 wal_size_bytes INTEGER, wal_mtime_secs INTEGER, row_count INTEGER, updated_at INTEGER,
 stamp TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS messages(
 id INTEGER PRIMARY KEY, source_shard TEXT NOT NULL, chat_username TEXT NOT NULL,
 local_id INTEGER NOT NULL, server_id INTEGER NOT NULL, sort_seq INTEGER NOT NULL,
 create_time INTEGER NOT NULL, local_type INTEGER NOT NULL, base_type INTEGER NOT NULL,
 sub_type INTEGER NOT NULL, is_self INTEGER NOT NULL, is_revoke INTEGER NOT NULL,
 sender_username TEXT, content TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS revoked ON messages(is_revoke,create_time DESC,sort_seq DESC);
CREATE INDEX IF NOT EXISTS source ON messages(source_shard);
CREATE INDEX IF NOT EXISTS chat ON messages(chat_username,create_time DESC);
CREATE INDEX IF NOT EXISTS kind ON messages(base_type,sub_type,create_time DESC);
CREATE INDEX IF NOT EXISTS server ON messages(server_id);";

const SUFFIXES: [&str; 4] = ["", "-journal", "-wal", "-shm"];

fn locked(dbs: &Databases<'_>) -> Result<(PathBuf, fs::File)> {
    let dir = paths::private_subdir(dbs.root, dbs.cache, &Path::new("index").join(dbs.wxid))?;
    let lock = paths::lock_with_timeout(&dir, "index.lock".as_ref(), Duration::from_secs(3))?;
    Ok((index_path(dbs)?, lock))
}

pub(crate) fn index_path(dbs: &Databases<'_>) -> Result<PathBuf> {
    let dir = dbs.cache.join("index").join(dbs.wxid);
    let path = dir.join("messages.index.db");
    paths::outside_source(dbs.root, &path)?;
    for suffix in SUFFIXES {
        let file = paths::suffixed(&path, suffix);
        match fs::symlink_metadata(&file) {
            Ok(meta) => {
                ensure!(meta.is_file(), "索引必须是普通文件");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    ensure!(meta.nlink() == 1, "索引不能为硬链接");
                }
                #[cfg(windows)]
                {
                    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
                    use windows_sys::Win32::Storage::FileSystem::{
                        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
                        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
                    };
                    let handle = fs::File::options()
                        .access_mode(0)
                        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                        .open(&file)?;
                    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
                    // 句柄在调用期间有效，只有成功时才读取系统填充的结构。
                    let info = unsafe {
                        if GetFileInformationByHandle(handle.as_raw_handle(), info.as_mut_ptr())
                            == 0
                        {
                            return Err(std::io::Error::last_os_error().into());
                        }
                        info.assume_init()
                    };
                    ensure!(
                        info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                        "索引不能为重解析点"
                    );
                    ensure!(info.nNumberOfLinks == 1, "索引不能为硬链接");
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(path)
}

fn message_shards(dbs: &[Db]) -> impl Iterator<Item = &Db> {
    dbs.iter()
        .filter(|d| d.category == "message" && Scope::Chat.includes(&d.rel_path))
}

fn indexed_stamps(db: &Connection) -> rusqlite::Result<HashMap<String, String>> {
    db.prepare("SELECT rel_path,stamp FROM shards")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect()
}

fn signature(dbs: &Databases<'_>, shard: &Db) -> Result<String> {
    // 密钥可能被移除，此时源文件的戳仍然不变。
    if let Some(salt) = &shard.salt_hex {
        let key = dbs
            .store
            .keys
            .get(&shard.rel_path)
            .filter(|k| &k.salt_hex == salt)
            .context("密钥缺失或已失效")?;
        ensure!(
            super::sqlcipher::verify_db_key(&shard.abs_path, &key.bytes()?, key.mode)?
                == Some(key.mode),
            "密钥已失效"
        );
    }
    // 完整戳包含源路径和纳秒精度，避免切换数据根目录或同秒追加时误命中。
    // 视频号和小程序的可搜索字段已更新，旧索引按分片重建。
    Ok(serde_json::to_string(&("rich-v4", Stamp::read(shard)?))?)
}

fn status(db: &Connection, path: &Path) -> Result<Value> {
    let (shards, rows): (i64, i64) = db.query_row(
        "SELECT count(*),coalesce(sum(row_count),0) FROM shards",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let fts: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='messages_fts')",
        [],
        |r| r.get(0),
    )?;
    Ok(
        json!({"exists":true,"path":path,"shard_count":shards,"row_count":rows,"fts_enabled":fts,"size_bytes":fs::metadata(path)?.len()}),
    )
}

pub fn run(dbs: &Databases<'_>, cmd: &Command) -> Result<Value> {
    if let Command::Build { rebuild, with_fts } = cmd {
        let book = crate::cli::contact_book_or_empty(dbs);
        return Ok(sync(dbs, &book, *rebuild, *with_fts)?.summary);
    }
    if matches!(cmd, Command::Clear) {
        let (path, _lock) = locked(dbs)?;
        let exists = path.try_exists()?;
        for suffix in SUFFIXES {
            let file = paths::suffixed(&path, suffix);
            if file.try_exists()? {
                fs::remove_file(file)?;
            }
        }
        return Ok(json!({"cleared":exists,"path":path}));
    }
    let path = index_path(dbs)?;
    let (mut summary, mut old) = if path.try_exists()? {
        let read = || -> Result<_> {
            let db = crate::domain::open_readonly(&path)?;
            db.busy_timeout(Duration::ZERO)?;
            db.execute_batch("BEGIN")?;
            Ok((status(&db, &path)?, indexed_stamps(&db)?))
        };
        match read() {
            Ok(r) => r,
            Err(e)
                if e.downcast_ref::<rusqlite::Error>().is_some_and(|e| {
                    matches!(
                        e.sqlite_error_code(),
                        Some(
                            rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                        )
                    )
                }) =>
            {
                return Ok(json!({"exists":true,"busy":true,"path":path}))
            }
            Err(e) => return Err(e),
        }
    } else {
        (
            json!({"exists":false,"path":path,"shard_count":0,"row_count":0,"fts_enabled":false}),
            HashMap::new(),
        )
    };
    let mut missing = Vec::new();
    let mut stale = Vec::new();
    for shard in message_shards(dbs.dbs) {
        match old.remove(&shard.rel_path) {
            None => missing.push(&shard.rel_path),
            Some(stamp) if signature(dbs, shard).is_ok_and(|s| s == stamp) => (),
            Some(_) => stale.push(shard.rel_path.clone()),
        }
    }
    stale.extend(old.into_keys());
    stale.sort_unstable();
    summary["missing_shards"] = json!(missing);
    summary["stale_shards"] = json!(stale);
    Ok(summary)
}

pub struct Index {
    pub db: Connection,
    pub coverage: message::Coverage,
    _lock: fs::File,
    summary: Value,
}

// 每个 Unicode 标量独立编码为一个词，短中文、标点和任意子串均可用 FTS 短语召回。
fn tokens(text: &str) -> String {
    let mut result = String::new();
    for c in text.to_lowercase().chars() {
        write!(result, "u{:x} ", c as u32).unwrap();
    }
    result
}
fn searchable(m: &message::Message) -> String {
    let mut result = tokens(&m.content);
    if m.msg_type != "text" {
        result.push_str(&tokens(m.raw.as_deref().unwrap_or_default()));
        for obj in m.forwarded_items.iter().chain(m.meta.iter()) {
            if let Some(obj) = obj.as_object() {
                for v in obj.values() {
                    if let Some(s) = v.as_str() {
                        result.push_str(&tokens(s))
                    } else if v.is_number() {
                        result.push_str(&tokens(&v.to_string()))
                    }
                }
            }
        }
    }
    result
}
pub type Candidates = HashMap<String, HashMap<String, Vec<i64>>>;
pub fn candidates(
    dbs: &Databases<'_>,
    book: &ContactBook,
    keyword: &str,
    since: Option<i64>,
    until: Option<i64>,
) -> Result<Option<Candidates>> {
    let path = index_path(dbs)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    // 读锁内核对所有分片，包括删除和密钥失效。命中时不进入建表和写事务。
    let (path, lock) = locked(dbs)?;
    let db = crate::domain::open_readonly(&path)?;
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='messages_fts')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(None);
    }
    let stamps = indexed_stamps(&db)?;
    let fresh = stamps.len() == message_shards(dbs.dbs).count()
        && message_shards(dbs.dbs).all(|s| {
            stamps
                .get(&s.rel_path)
                .is_some_and(|old| signature(dbs, s).is_ok_and(|now| &now == old))
        });
    if fresh {
        return search_candidates(&db, keyword, since, until).map(Some);
    }
    drop(db);
    drop(lock);
    let index = sync(dbs, book, false, false)?;
    if !index.coverage.is_empty() {
        return Ok(None);
    }
    search_candidates(&index.db, keyword, since, until).map(Some)
}

fn search_candidates(
    db: &Connection,
    keyword: &str,
    since: Option<i64>,
    until: Option<i64>,
) -> Result<Candidates> {
    let mut stmt=db.prepare("SELECT source_shard,chat_username,local_id FROM messages_fts JOIN messages ON messages.id=messages_fts.rowid WHERE messages_fts MATCH ? AND create_time BETWEEN ? AND ?")?;
    let phrase = tokens(&keyword.chars().take(64).collect::<String>());
    let mut rows = stmt.query(params![
        format!("grams:\"{phrase}\""),
        since.unwrap_or(i64::MIN),
        until.unwrap_or(i64::MAX)
    ])?;
    let mut hits = Candidates::new();
    let mut tables = HashMap::new();
    while let Some(r) = rows.next()? {
        let id: String = r.get(1)?;
        hits.entry(r.get(0)?)
            .or_default()
            .entry(
                tables
                    .entry(id.clone())
                    .or_insert_with(|| message::table_name(&id))
                    .clone(),
            )
            .or_default()
            .push(r.get(2)?);
        if id.starts_with("Msg_") {
            hits.entry(r.get(0)?)
                .or_default()
                .entry(id)
                .or_default()
                .push(r.get(2)?);
        }
    }
    Ok(hits)
}

fn remove(db: &Connection, rel: &str, fts: bool) -> Result<()> {
    if fts {
        db.execute("DELETE FROM messages_fts WHERE rowid IN (SELECT id FROM messages WHERE source_shard=?)",[rel])?;
    }
    db.execute("DELETE FROM messages WHERE source_shard=?", [rel])?;
    db.execute("DELETE FROM shards WHERE rel_path=?", [rel])?;
    Ok(())
}

pub fn sync(
    dbs: &Databases<'_>,
    book: &ContactBook,
    rebuild: bool,
    with_fts: bool,
) -> Result<Index> {
    let (path, lock) = locked(dbs)?;
    if !path.try_exists()? {
        paths::write_private(&path, &[])?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    let mut db = Connection::open(&path)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")?;
    let mut tx = db.transaction()?;
    tx.execute_batch(SCHEMA)?;
    let existing: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='messages_fts')",
        [],
        |r| r.get(0),
    )?;
    let fts = existing || with_fts;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 3 {
        tx.execute_batch(
            "ALTER TABLE messages ADD COLUMN revoke_basis TEXT;
        ALTER TABLE messages ADD COLUMN decode_error INTEGER DEFAULT 0;
        DROP TABLE IF EXISTS messages_fts; PRAGMA user_version=3;",
        )?;
    }
    let rebuild = rebuild || version < 3 || (with_fts && !existing);
    if fts && (version < 3 || !existing) {
        tx.execute_batch("CREATE VIRTUAL TABLE messages_fts USING fts5(content,grams,content='',contentless_delete=1);").context("无法启用 FTS5 全文索引")?;
    }
    let mut old = indexed_stamps(&tx)?;
    let (mut rebuilt, mut skipped) = (0, 0);
    let mut unreadable = message::Coverage::default();
    let total = message_shards(dbs.dbs).count();
    for (i, shard) in message_shards(dbs.dbs).enumerate() {
        eprintln!("[{}/{total}] 索引 {} ...", i + 1, shard.rel_path);
        let rel = &shard.rel_path;
        let previous = old.remove(rel);
        let stamp = match signature(dbs, shard) {
            Ok(stamp) => stamp,
            Err(err) => {
                eprintln!("警告：跳过分片 {rel}：{err:#}");
                remove(&tx, rel, fts)?;
                unreadable.push(message::ShardError::classify(dbs, shard, false, &err));
                continue;
            }
        };
        if !rebuild && previous.as_ref() == Some(&stamp) {
            skipped += 1;
            continue;
        }
        remove(&tx, rel, fts)?;
        let scoped = Databases {
            dbs: std::slice::from_ref(shard),
            ..*dbs
        };
        let mut count = 0i64;
        // 先删除旧索引，再用保存点隔离读取中途失败时已写入的消息。
        let batch = tx.savepoint()?;
        let mut write_error = None;
        let scan = {
            let mut insert = batch.prepare(
                "INSERT INTO messages(source_shard,chat_username,local_id,server_id,sort_seq,
                    create_time,local_type,base_type,sub_type,is_self,is_revoke,sender_username,content,revoke_basis,decode_error)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            )?;
            let mut fulltext = fts
                .then(|| {
                    batch.prepare("INSERT INTO messages_fts(rowid,content,grams) VALUES(?,?,?)")
                })
                .transpose()?;
            message::scan_shards(&scoped, book, |s| {
                s.each(&[], None, None, &[], |m| {
                    let packed = (i64::from(m.sub_type) << 32) | i64::from(m.base_type);
                    if let Err(err) = insert
                        .execute(params![
                            rel,
                            m.chat_username,
                            m.local_id,
                            m.server_id,
                            m.sort_seq,
                            m.create_time,
                            packed,
                            m.base_type,
                            m.effective_subtype(),
                            m.is_self,
                            m.is_revoke(),
                            m.sender_username,
                            m.content,
                            m.revoke_basis,
                            m.decode_error
                        ])
                        .and_then(|_| {
                            if let Some(stmt) = &mut fulltext {
                                stmt.execute(params![
                                    batch.last_insert_rowid(),
                                    m.content,
                                    searchable(&m)
                                ])?;
                            }
                            Ok(())
                        })
                    {
                        // 保留索引写入错误交给外层，避免误报为分片读取失败。
                        write_error = Some(err);
                        anyhow::bail!("写入消息索引失败");
                    }
                    count += 1;
                    Ok(())
                })
            })
        };
        if let Some(err) = write_error {
            return Err(err.into());
        }
        let failure = scan.1.shard_errors.into_iter().next().or_else(|| {
            let err = match signature(dbs, shard) {
                Ok(s) if s == stamp => return None,
                Ok(_) => crate::core::cache::SourceChanged.into(),
                Err(err) => err,
            };
            eprintln!("警告：跳过分片 {rel}：索引期间分片发生变化或不可读");
            Some(message::ShardError::classify(dbs, shard, false, &err))
        });
        if let Some(error) = failure {
            // 保存点默认回滚，显式结束以传播回滚错误。
            batch.finish()?;
            unreadable.push(error);
            continue;
        }
        batch.commit()?;
        tx.execute(
            "INSERT INTO shards VALUES(?,?,?,?,?,?,?,?)",
            params![
                rel,
                shard.size_bytes,
                shard.mtime_secs,
                shard.wal_size_bytes,
                shard.wal_mtime_secs,
                count,
                paths::now(),
                stamp
            ],
        )?;
        rebuilt += 1;
    }
    for rel in old.keys() {
        remove(&tx, rel, fts)?;
    }
    // 即使没有可读分片，也要先提交旧索引的清理。
    tx.commit()?;
    ensure!(
        unreadable.is_empty() || rebuilt + skipped > 0,
        "没有可读的消息分片"
    );
    let mut summary = status(&db, &path)?;
    summary["rebuilt_shards"] = json!(rebuilt);
    summary["skipped_shards"] = json!(skipped);
    summary["removed_shards"] = json!(old.len());
    summary["unreadable_shards"] = json!(unreadable.skipped_shards);
    summary["shard_errors"] = json!(unreadable.shard_errors);
    Ok(Index {
        db,
        coverage: unreadable,
        _lock: lock,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{accounts, keystore, sqlcipher::KeyMode};

    const KEY: [u8; 32] = [7; 32];
    const PLAIN: &str = "message/message_0.db";
    const ENCRYPTED: &str = "message/message_1.db";

    fn create_shard(path: &Path, encrypted: bool) -> Result<()> {
        use aes::Aes256;
        use cbc::cipher::{block_padding::NoPadding, BlockEncryptMut, KeyIvInit};
        use hmac::{Hmac, Mac};
        use pbkdf2::pbkdf2_hmac_array;
        use rusqlite::ffi;
        use sha2::Sha512;

        let db = Connection::open(path)?;
        if encrypted {
            // 在分配首页前为每页的 IV 和 HMAC 预留空间。
            let mut reserve = 80_i32;
            let rc = unsafe {
                ffi::sqlite3_file_control(
                    db.handle(),
                    c"main".as_ptr(),
                    ffi::SQLITE_FCNTL_RESERVE_BYTES,
                    (&mut reserve as *mut i32).cast(),
                )
            };
            assert_eq!(rc, ffi::SQLITE_OK);
        }
        let table = message::table_name("peer");
        db.execute_batch(&format!(
            "PRAGMA page_size=4096;
             CREATE TABLE Name2Id(user_name); INSERT INTO Name2Id VALUES('peer');
             CREATE TABLE {table}(local_id INTEGER PRIMARY KEY,server_id,sort_seq,create_time,
                 local_type,real_sender_id,message_content,compress_content,WCDB_CT_message_content);
             INSERT INTO {table} VALUES(1,2,3,4,10000,1,'撤回了一条消息',NULL,NULL);"
        ))?;
        drop(db);
        if encrypted {
            let mut bytes = fs::read(path)?;
            let mac_key = pbkdf2_hmac_array::<Sha512, 32>(&KEY, &[1 ^ 0x3a; 16], 2);
            bytes[..16].fill(1);
            for (i, page) in bytes.as_chunks_mut::<4096>().0.iter_mut().enumerate() {
                let start = if i == 0 { 16 } else { 0 };
                let iv = [i as u8; 16];
                let data = &mut page[start..4016];
                cbc::Encryptor::<Aes256>::new(&KEY.into(), &iv.into())
                    .encrypt_padded_mut::<NoPadding>(data, data.len())
                    .unwrap();
                page[4016..4032].copy_from_slice(&iv);
                let mut mac = Hmac::<Sha512>::new_from_slice(&mac_key)?;
                mac.update(&page[start..4032]);
                mac.update(&(i as u32 + 1).to_le_bytes());
                page[4032..].copy_from_slice(&mac.finalize().into_bytes());
            }
            fs::write(path, bytes)?;
        }
        Ok(())
    }

    #[test]
    fn partial_index_serves_revocations_and_retries_after_key_import() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("source");
        let storage = root.join("demo/db_storage");
        let cache = tmp.path().join("cache");
        let data = tmp.path().join("data");
        fs::create_dir_all(storage.join("message"))?;
        create_shard(&storage.join(PLAIN), false)?;
        create_shard(&storage.join(ENCRYPTED), true)?;
        let shards = accounts::discover(&root)?[0].scan()?;
        let dbs = Databases {
            root: &root,
            cache: &cache,
            wxid: "demo",
            dbs: &shards,
            store: &keystore::Store::load(&data, "demo")?,
        };
        let build = Command::Build {
            rebuild: false,
            with_fts: false,
        };
        assert_eq!(
            run(&dbs, &Command::Status)?["missing_shards"],
            json!([PLAIN, ENCRYPTED])
        );
        let first = run(&dbs, &build)?;
        assert_eq!(first["rebuilt_shards"], 1);
        assert_eq!(first["row_count"], 1);
        assert_eq!(first["unreadable_shards"], json!([ENCRYPTED]));
        let status = run(&dbs, &Command::Status)?;
        assert_eq!(status["missing_shards"], json!([ENCRYPTED]));
        assert_eq!(status["stale_shards"], json!([]));

        // 只有索引中的编号是 42，直扫回退会读到 1。
        let path = first["path"].as_str().unwrap();
        Connection::open(path)?.execute("UPDATE messages SET local_id=42", [])?;
        let book = ContactBook::default();
        let (notices, skipped) =
            message::revoked(&dbs, &book, &[], None, None, 10, 0, 0, false, false)?;
        assert_eq!(skipped.skipped_shards, [ENCRYPTED]);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].local_id, 42);

        assert!(keystore::merge_verified_keys(
            &root,
            &data,
            "demo",
            &shards[1],
            &KEY,
            KeyMode::Raw
        )?);
        let unlocked = Databases {
            store: &keystore::Store::load(&data, "demo")?,
            ..dbs
        };
        let next = run(&unlocked, &build)?;
        assert_eq!(next["rebuilt_shards"], 1);
        assert_eq!(next["skipped_shards"], 1);
        assert_eq!(next["row_count"], 2);
        assert_eq!(next["unreadable_shards"], json!([]));
        assert_eq!(
            run(&unlocked, &Command::Status)?["missing_shards"],
            json!([])
        );

        let mut wrong = serde_json::to_value(unlocked.store)?;
        wrong["keys"][ENCRYPTED]["key_hex"] = json!(hex::encode([8; 32]));
        let invalid = Databases {
            store: &serde_json::from_value(wrong)?,
            ..unlocked
        };
        assert_eq!(
            run(&invalid, &Command::Status)?["stale_shards"],
            json!([ENCRYPTED])
        );
        let (_, guard) = locked(&unlocked)?;
        assert_eq!(run(&unlocked, &Command::Status)?["row_count"], 2);
        assert!(run(&unlocked, &build)
            .unwrap_err()
            .to_string()
            .contains("等待写锁超时"));
        drop(guard);
        let writer = Connection::open(path)?;
        writer.execute_batch("BEGIN EXCLUSIVE")?;
        assert_eq!(run(&unlocked, &Command::Status)?["busy"], true);
        writer.execute_batch("ROLLBACK")?;
        // 丢失密钥时，即使文件未变也不能复用旧索引。
        assert_eq!(run(&dbs, &build)?["row_count"], 1);
        Connection::open(storage.join(PLAIN))?.execute_batch("CREATE TABLE changed(x)")?;
        let status = run(&dbs, &Command::Status)?;
        assert_eq!(status["missing_shards"], json!([ENCRYPTED]));
        assert_eq!(status["stale_shards"], json!([PLAIN]));

        // 第一条消息写入后第二条解码失败，旧行和半成品都应清除。
        Connection::open(storage.join(PLAIN))?.execute_batch(&format!(
            "INSERT INTO {} VALUES(2,3,'invalid',5,1,1,'broken',NULL,NULL)",
            message::table_name("peer")
        ))?;
        assert!(run(&dbs, &build).is_err());
        assert_eq!(run(&dbs, &Command::Status)?["shard_count"], 0);
        assert_eq!(
            Connection::open(path)?
                .query_row("SELECT count(*) FROM messages", [], |r| r.get::<_, i64>(0))?,
            0
        );
        let empty = Databases { dbs: &[], ..dbs };
        assert_eq!(run(&empty, &build)?["unreadable_shards"], json!([]));
        Ok(())
    }

    #[test]
    fn removal_is_shard_scoped_and_transactional() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(SCHEMA)?;
        db.execute_batch("INSERT INTO shards(rel_path,stamp) VALUES ('a','1'),('b','2')")?;
        {
            let tx = db.transaction()?;
            remove(&tx, "a", false)?;
        }
        assert_eq!(
            db.query_row("SELECT count(*) FROM shards", [], |r| r.get::<_, i64>(0))?,
            2
        );
        remove(&db, "b", false)?;
        assert_eq!(
            db.query_row("SELECT rel_path FROM shards", [], |r| r.get::<_, String>(0))?,
            "a"
        );
        Ok(())
    }
}
