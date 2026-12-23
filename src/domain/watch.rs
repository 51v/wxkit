use super::{
    message::{self, Message, Progress},
    state::State,
    Databases,
};
use crate::{
    cli::{contact_book_or_empty, resolve_chat_username},
    core::{
        accounts::{Account, Scope},
        cache::Stamp,
    },
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::Path,
    thread,
    time::{Duration, Instant},
};

#[derive(clap::Args)]
pub struct Options {
    /// 限定会话，可重复指定
    #[arg(long)]
    chat: Vec<String>,
    /// 新监听状态从此时间起读取，省略时先建立基线
    #[arg(long, allow_negative_numbers = true)]
    since: Option<String>,
    /// 时区偏移，默认本机当前偏移
    #[arg(long, allow_hyphen_values = true)]
    tz: Option<String>,
    /// 轮询间隔（毫秒），至少 200
    #[arg(long,default_value_t=1000,value_parser=clap::value_parser!(u64).range(200..))]
    interval_ms: u64,
    /// 保存和恢复监听进度的名称
    #[arg(long, default_value = "default")]
    state: String,
    /// 标准输出的事件格式
    #[arg(long,default_value="ndjson",value_parser=["ndjson","sse","text"])]
    format: String,
    /// 轮询一次后退出
    #[arg(long)]
    once: bool,
    /// 输出指定数量的事件后退出
    #[arg(long)]
    max_events: Option<usize>,
    /// 最长监听时间（秒）
    #[arg(long)]
    timeout_secs: Option<u64>,
    /// 事件中附带原始消息内容
    #[arg(long)]
    raw: bool,
    /// 读取已有进度但不保存本次进度
    #[arg(long)]
    peek: bool,
    /// 仅显式指定时将消息发送到此 URL
    #[arg(long)]
    webhook: Option<reqwest::Url>,
}

#[derive(Serialize, Deserialize, Default)]
struct Checkpoint {
    source_root: std::path::PathBuf,
    all_chats: bool,
    since: Option<i64>,
    positions: BTreeMap<String, Progress>,
}

#[derive(Serialize)]
pub struct Event<'a> {
    event: &'static str,
    wxid: &'a str,
    chat_username: &'a str,
    chat_name: &'a str,
    message: &'a Message,
}

impl Event<'_> {
    pub fn sse(&self, w: &mut impl Write) -> Result<()> {
        write!(w, "event: message\ndata: ")?;
        serde_json::to_writer(&mut *w, self)?;
        writeln!(w, "\n")?;
        Ok(())
    }
}

pub struct Watcher {
    chats: Vec<String>,
    raw: bool,
    first: bool,
    state: Option<State>,
    checkpoint: Checkpoint,
    stamps: Vec<Stamp>,
}

impl Watcher {
    pub fn new(
        dbs: &Databases<'_>,
        chats: &[String],
        since: Option<&str>,
        tz: Option<&str>,
        raw: bool,
    ) -> Result<Self> {
        let book = contact_book_or_empty(dbs);
        let mut chats = chats
            .iter()
            .map(|s| resolve_chat_username(dbs, &book, s))
            .collect::<Result<Vec<_>>>()?;
        chats.sort();
        chats.dedup();
        let since = message::time_range_in_offset(since, None, tz)?.0;
        Ok(Self {
            chats,
            raw,
            first: true,
            state: None,
            checkpoint: Checkpoint {
                source_root: dbs.root.canonicalize()?,
                since,
                ..Default::default()
            },
            stamps: vec![],
        })
    }

    fn persist(
        &mut self,
        dbs: &Databases<'_>,
        data: &Path,
        name: &str,
        peek: bool,
        timeout: Option<Duration>,
    ) -> Result<()> {
        let state = State::open_timed(
            dbs.root,
            data,
            &Path::new("watch-checkpoints").join(dbs.wxid),
            name,
            timeout,
        )?;
        if let Some(saved) = state
            .read::<Checkpoint>()
            .context("监听状态已过期或损坏，请更换 --state")?
        {
            ensure!(
                saved.source_root == self.checkpoint.source_root,
                "监听状态属于其他数据源，请更换 --state"
            );
            ensure!(
                !self.first || self.checkpoint.since.is_none(),
                "已有监听状态，指定 --since 请更换 --state"
            );
            self.checkpoint = saved;
        }
        if !peek {
            self.state = Some(state);
        }
        Ok(())
    }

    pub fn poll_once(
        &mut self,
        account: &Account,
        dbs: &Databases<'_>,
        limit: usize,
        mut emit: impl FnMut(&Event<'_>) -> Result<()>,
    ) -> Result<usize> {
        let scanned = account.scan()?;
        let stamps = scanned
            .iter()
            .filter(|d| Scope::Chat.includes(&d.rel_path))
            .map(Stamp::read)
            .collect::<Result<Vec<_>>>()?;
        if !self.first && !self.stamps.is_empty() && self.stamps == stamps {
            return Ok(0);
        }
        let dbs = Databases {
            dbs: &scanned,
            ..*dbs
        };
        let book = contact_book_or_empty(&dbs);
        let initial =
            self.first && !self.checkpoint.all_chats && self.checkpoint.positions.is_empty();
        let q = message::Query {
            chat: None,
            server_ids: None,
            keyword: None,
            since: self.checkpoint.since,
            until: None,
            raw: self.raw,
            limit,
            offset: 0,
            desc: false,
        };
        let baseline = self.first && !self.checkpoint.all_chats && (!initial || q.since.is_none());
        if baseline {
            message::baseline(&dbs, &book, &q, &self.chats, &mut self.checkpoint.positions)?;
        }
        if self.chats.is_empty() {
            self.checkpoint.all_chats = true;
        }
        for chat in &self.chats {
            self.checkpoint.positions.entry(chat.clone()).or_default();
        }
        let batch = if initial && baseline {
            message::Changes::default()
        } else {
            message::changes(
                &dbs,
                &book,
                &q,
                &self.chats,
                &self.checkpoint.positions,
                None,
            )?
        };
        let mut count = 0;
        let delivered = batch.rows.into_iter().try_for_each(|m| -> Result<()> {
            emit(&Event {
                event: "message",
                wxid: dbs.wxid,
                chat_username: &m.chat_username,
                chat_name: &m.chat_name,
                message: &m,
            })?;
            self.checkpoint
                .positions
                .entry(m.chat_username.clone())
                .or_default()
                .advance(&m);
            count += 1;
            Ok(())
        });
        let copies = delivered.is_ok() && !batch.copies.is_empty();
        if copies {
            message::Changes::finish(batch.copies, &mut self.checkpoint.positions);
        }
        if self.first || count > 0 || copies {
            if let Some(state) = &self.state {
                state.save(&self.checkpoint)?;
            }
        }
        delivered?;
        self.first = false;
        if count < limit {
            self.stamps = stamps;
        } else {
            self.stamps.clear();
        }
        Ok(count)
    }
}

pub fn run(account: &Account, dbs: &Databases<'_>, data: &Path, o: &Options) -> Result<()> {
    let mut watcher = Watcher::new(dbs, &o.chat, o.since.as_deref(), o.tz.as_deref(), o.raw)?;
    let webhook = if let Some(url) = &o.webhook {
        ensure!(
            matches!(url.scheme(), "http" | "https"),
            "webhook 仅支持 HTTP 或 HTTPS"
        );
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Some((rt, client, url))
    } else {
        None
    };
    let start = Instant::now();
    let timeout = o
        .timeout_secs
        .map(Duration::from_secs)
        .unwrap_or(Duration::MAX);
    let mut left = o.max_events.unwrap_or(usize::MAX);
    let mut w = io::stdout().lock();
    while left > 0 && start.elapsed() < timeout {
        // 每轮只在读取进度到提交事件期间持锁，允许其他进程在两轮间预览。
        if watcher.first || !o.peek {
            watcher.persist(
                dbs,
                data,
                &o.state,
                o.peek,
                o.timeout_secs
                    .map(|_| timeout.saturating_sub(start.elapsed())),
            )?;
            if start.elapsed() >= timeout {
                break;
            }
        }
        let result = watcher.poll_once(account, dbs, left, |e| {
            match o.format.as_str() {
                "sse" => e.sse(&mut w)?,
                "text" => writeln!(
                    w,
                    "[{}] {} {}",
                    e.message.create_time, e.chat_name, e.message.content
                )?,
                _ => {
                    serde_json::to_writer(&mut w, e)?;
                    writeln!(w)?;
                }
            }
            w.flush()?;
            if let Some((rt, client, url)) = &webhook {
                for attempt in 1..=3 {
                    let request = client
                        .post((*url).clone())
                        .timeout(
                            Duration::from_secs(5).min(timeout.saturating_sub(start.elapsed())),
                        )
                        .header("Content-Type", "application/json")
                        .body(serde_json::to_vec(e)?);
                    match rt.block_on(async { request.send().await }) {
                        Ok(resp) if resp.status().is_success() => return Ok(()),
                        Ok(resp) => eprintln!("webhook 推送失败：HTTP {}", resp.status().as_u16()),
                        Err(err) => eprintln!("webhook 推送失败：{}", err.without_url()),
                    }
                    ensure!(
                        attempt < 3,
                        "Webhook 连续失败 3 次，已停止，本条未推进检查点"
                    );
                    thread::sleep(Duration::from_millis(200 * attempt));
                }
            }
            Ok(())
        });
        watcher.state = None;
        left -= result?;
        if o.once || left == 0 {
            break;
        }
        thread::sleep(
            Duration::from_millis(o.interval_ms).min(timeout.saturating_sub(start.elapsed())),
        );
    }
    Ok(())
}

#[test]
fn failed_batch_resumes_at_first_undelivered_message() -> Result<()> {
    use crate::core::keystore::Store;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("source");
    let data = tmp.path().join("data");
    let account = Account {
        wxid: "demo".into(),
        storage: root.join("demo/db_storage"),
    };
    let dir = account.storage.join("message");
    std::fs::create_dir_all(&dir)?;
    let db = rusqlite::Connection::open(dir.join("message_0.db"))?;
    let table = message::table_name("peer");
    db.execute_batch(&format!("CREATE TABLE Name2Id(user_name);INSERT INTO Name2Id VALUES('peer');
        CREATE TABLE {table}(local_id INTEGER PRIMARY KEY,server_id,sort_seq,create_time,local_type,real_sender_id,message_content,compress_content,WCDB_CT_message_content);
        INSERT INTO {table} VALUES (1,200,1,100,1,1,'first',NULL,NULL),(2,100,1,100,1,1,'second',NULL,NULL),
        (3,300,1,90,'broken',1,'out of batch',NULL,NULL);"))?;
    let dbs = Databases {
        root: &root,
        cache: &tmp.path().join("cache"),
        wxid: "demo",
        store: &Store::load(&data, "demo")?,
        dbs: &account.scan()?,
    };
    {
        let mut w = Watcher::new(&dbs, &[], Some("0"), None, false)?;
        w.persist(&dbs, &data, "test", false, None)?;
        let err = w
            .poll_once(&account, &dbs, 2, |event| {
                ensure!(event.message.local_id != 2, "emit failed");
                Ok(())
            })
            .unwrap_err();
        assert_eq!(err.to_string(), "emit failed");
    }
    let mut w = Watcher::new(&dbs, &[], None, None, false)?;
    w.persist(&dbs, &data, "test", false, None)?;
    assert_eq!(
        w.poll_once(&account, &dbs, 1, |e| {
            assert_eq!(e.message.local_id, 2);
            Ok(())
        })?,
        1
    );
    Ok(())
}
