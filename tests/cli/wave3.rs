use super::{contacts, Fixture, ACCOUNT, ROOM};
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{fs, path::Path};

const PEER: &str = "wxid_friend";

fn create(f: &Fixture, n: u32) -> Result<Connection> {
    let dir = f.root.join(ACCOUNT).join("db_storage/message");
    fs::create_dir_all(&dir)?;
    let db = Connection::open(dir.join(format!("message_{n}.db")))?;
    db.execute_batch("CREATE TABLE Name2Id(user_name); INSERT INTO Name2Id VALUES('wxid_self'),('wxid_friend'),('demo@chatroom'),('gh_demo'),('filehelper')")?;
    for id in [PEER, ROOM, "gh_demo", "filehelper"] {
        create_chat_table(&db, id)?;
    }
    Ok(db)
}

fn create_chat_table(db: &Connection, id: &str) -> Result<()> {
    db.execute_batch(&format!("CREATE TABLE Msg_{:x}(local_id INTEGER PRIMARY KEY,server_id,sort_seq,create_time,local_type,real_sender_id,message_content,compress_content,WCDB_CT_message_content)",md5::compute(id)))?;
    Ok(())
}

fn add(
    db: &Connection,
    chat: &str,
    id: i64,
    t: i64,
    kind: i64,
    sender: i64,
    body: &str,
) -> Result<()> {
    let kind = if matches!(kind, 6 | 19 | 33 | 36 | 2000 | 2001) {
        (kind << 32) | 49
    } else {
        kind
    };
    db.execute(&format!("INSERT INTO Msg_{:x}(server_id,sort_seq,create_time,local_type,real_sender_id,message_content) VALUES(?1,?1,?2,?3,?4,?5)",md5::compute(chat)),params![id,t,kind,sender,body])?;
    Ok(())
}

#[test]
fn timed_search_refreshes_only_changed_shards() -> Result<()> {
    let f = Fixture::new()?;
    let a = create(&f, 0)?;
    let b = create(&f, 1)?;
    add(&a, PEER, 1, 10, 1, 2, "history")?;
    add(&b, PEER, 2, 30, 1, 2, "history")?;
    f.json(&["index", "build", "--with-fts"])?;
    let check = |count: usize| -> Result<()> {
        let mut args = vec![
            "messages", "search", "history", "--since", "20", "--until", "40",
        ];
        let indexed = f.json(&args)?;
        args.push("--no-index");
        let scanned = f.json(&args)?;
        assert_eq!(indexed["search_engine"], "fts_index");
        assert_eq!(indexed["messages"], scanned["messages"]);
        assert_eq!(indexed["messages"].as_array().unwrap().len(), count);
        Ok(())
    };
    check(1)?;
    add(&a, PEER, 3, 40, 1, 2, "history")?;
    check(2)?;
    assert_eq!(f.json(&["index", "build"])?["skipped_shards"], 2);
    Ok(())
}

#[test]
fn index_incremental_wal_revoke_fts_and_clear() -> Result<()> {
    let f = Fixture::new()?;
    let a = create(&f, 0)?;
    a.execute_batch("PRAGMA journal_mode=WAL;")?;
    let b = create(&f, 1)?;
    add(&a, PEER, 1, 10, 1, 1, "alpha")?;
    add(&b, PEER, 2, 11, 10002, 2, "notification")?;
    add(&b, PEER, 3, 12, 10000, 2, "Recalled a message")?;
    assert_eq!(f.json(&["index", "status"])?["exists"], false);
    let direct = f.run(&["messages", "revoked"])?;
    assert!(String::from_utf8_lossy(&direct.stderr).contains("本次已直扫"));
    assert_eq!(f.json(&["index", "status"])?["exists"], false);
    assert!(!f.run(&["messages", "revoked", "--raw"])?.status.success());
    let build = || f.json(&["index", "build"]);
    let first = build()?;
    assert_eq!(first["rebuilt_shards"], 2);
    assert_eq!(first["row_count"], 3);
    let meta = f.json(&["messages", "revoked", "--with-meta"])?;
    assert_eq!(meta["notices"][0]["server_id"], 3);
    assert_eq!(meta["skipped_shards"], serde_json::json!([]));
    let path = Path::new(first["path"].as_str().unwrap());
    assert!(path.ends_with(format!("index/{ACCOUNT}/messages.index.db")));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o600);
        assert_eq!(
            fs::metadata(path.parent().unwrap())?.permissions().mode() & 0o777,
            0o700
        );
    }
    let second = build()?;
    assert_eq!(second["skipped_shards"], 2);
    assert_eq!(second["rebuilt_shards"], 0);
    add(
        &a,
        PEER,
        0,
        20,
        10000,
        2,
        "<sysmsg><revokemsg><content>notice</content></revokemsg></sysmsg>",
    )?;
    add(&a, PEER, 4, 21, 1, 1, "beta")?;
    a.execute_batch(&format!(
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<510)
        INSERT INTO Msg_{:x}(server_id,sort_seq,create_time,local_type,message_content)
        SELECT i+10,i,30+i,1,'撤回' FROM n",
        md5::compute(PEER)
    ))?;
    let third = build()?;
    assert_eq!(third["skipped_shards"], 1);
    assert_eq!(third["rebuilt_shards"], 1);
    let status = f.json(&["index", "status"])?;
    let fts: bool = a.query_row("SELECT sqlite_compileoption_used('ENABLE_FTS5')", [], |r| {
        r.get(0)
    })?;
    assert_eq!(status["fts_enabled"], false);
    if fts {
        assert_eq!(
            f.json(&["index", "build", "--with-fts"])?["fts_enabled"],
            true
        );
        let index = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let hits: i64 = index.query_row(
            "SELECT count(*) FROM messages_fts WHERE messages_fts MATCH 'beta'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(hits, 1);
    }
    let indexed = f.json(&["messages", "revoked", "--after", "1"])?;
    assert_eq!(indexed.as_array().unwrap().len(), 3);
    assert_eq!(indexed[0]["notice"], "notice");
    assert_eq!(indexed[0]["detail"]["source_shard"], "message/message_0.db");
    assert_eq!(indexed[1]["detail"]["server_id"], 3);
    assert_eq!(indexed[0]["detail"]["before"][0]["content"], "alpha");
    assert_eq!(indexed[0]["detail"]["after"][0]["content"], "beta");
    assert_eq!(
        indexed,
        f.json(&["messages", "revoked", "--after", "1", "--no-index"])?
    );
    assert_eq!(
        f.json(&["index", "build", "--rebuild"])?["rebuilt_shards"],
        2
    );
    let source = f.root.join(ACCOUNT).join("db_storage/message");
    drop(b);
    fs::rename(source.join("message_1.db"), source.join("archived"))?;
    let removed = build()?;
    assert_eq!(removed["removed_shards"], 1);
    assert_eq!(removed["row_count"], 513);
    let bytes = fs::read(source.join("message_0.db"))?;
    let wal = fs::read(source.join("message_0.db-wal"))?;
    assert_eq!(f.json(&["index", "clear"])?["cleared"], true);
    assert!(!path.exists());
    assert_eq!(
        f.json(&["messages", "revoked", "--no-index"])?
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(!path.exists());
    f.json(&["messages", "revoked", "--use-index"])?;
    assert!(path.exists());
    assert_eq!(fs::read(source.join("message_0.db"))?, bytes);
    assert_eq!(fs::read(source.join("message_0.db-wal"))?, wal);
    Ok(())
}

#[test]
fn revoked_reports_coverage_on_both_paths() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("message/message_9.db", false, |db| {
        db.execute_batch("CREATE TABLE broken(a)")?;
        Ok(())
    })?;
    let failed = f.run(&["messages", "revoked"])?;
    assert!(!failed.status.success());
    assert!(!String::from_utf8_lossy(&failed.stderr).contains("本次已直扫"));
    let db = create(&f, 0)?;
    add(&db, PEER, 1, 11, 10002, 2, "notice")?;
    let out = f.tmp.path().join("archive");
    let export = [
        "messages",
        "export",
        "--chat",
        PEER,
        "--format",
        "jsonl",
        "--out",
        out.to_str().unwrap(),
    ];
    f.json(&export)?;
    fs::write(&out, "keep")?;
    assert!(!f.run(&export)?.status.success());
    assert_eq!(fs::read_to_string(out)?, "keep");
    let partial = f.run(&["messages", "revoked"])?;
    assert!(!String::from_utf8_lossy(&partial.stderr).contains("本次已直扫"));
    for flag in ["--no-index", "--use-index"] {
        let output = f.run(&["messages", "revoked", flag])?;
        assert!(String::from_utf8_lossy(&output.stderr).contains("message_9.db"));
        let result: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(result["skipped_shards"][0], "message/message_9.db");
        assert_eq!(result["notices"][0]["server_id"], 1);
    }
    f.assert_readonly()
}

#[test]
fn index_rejects_hard_links() -> Result<()> {
    let f = Fixture::new()?;
    drop(create(&f, 0)?);
    let status = f.json(&["index", "status"])?;
    let path = Path::new(status["path"].as_str().unwrap());
    fs::create_dir_all(path.parent().unwrap())?;
    let other = f.tmp.path().join("other");
    fs::write(&other, "keep")?;
    for suffix in ["-wal", "-journal", "-shm", ""] {
        let link = format!("{}{suffix}", path.display());
        fs::hard_link(&other, &link)?;
        assert!(!f.run(&["index", "clear"])?.status.success());
        fs::remove_file(link)?;
    }
    Ok(())
}

#[test]
fn audit_search_and_context() -> Result<()> {
    let f = Fixture::new()?;
    let a = create(&f, 0)?;
    let b = create(&f, 1)?;
    add(&a, PEER, 0, 1, 1, 2, "连续中文短语 A%B")?;
    add(&b, PEER, 0, 2, 10000, 2, "撤回了一条消息")?;
    add(
        &a,
        PEER,
        7,
        3,
        19,
        1,
        r#"<appmsg><title>合集</title><recorditem><![CDATA[<recordinfo><datalist><dataitem datatype="8"><sourcename>A</sourcename><sourcetime>10</sourcetime><datatitle>样例.pdf</datatitle><datasize>123</datasize></dataitem><dataitem datatype="1"/><dataitem datatype="1"/><dataitem datatype="1"><datadesc>中文&amp;转发</datadesc></dataitem></datalist></recordinfo>]]></recorditem></appmsg>"#,
    )?;
    add(
        &a,
        PEER,
        8,
        4,
        48,
        2,
        "<msg><location label='示例公园' x='1.25' y='2' token='privateMarker'/></msg>",
    )?;
    add(
        &a,
        PEER,
        9,
        5,
        49,
        2,
        "<appmsg><title>正文</title><url>https://example.invalid/path?key=secretABC</url></appmsg>",
    )?;
    let list = f.json(&["messages", "list", "--chat", PEER])?;
    assert_eq!(list["messages"][2]["forwarded_count"], 4);
    assert_eq!(
        list["messages"][2]["forwarded_items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let full = f.json(&["messages", "context", "--chat", PEER, "--server-id", "7"])?;
    assert_eq!(full["anchor"]["forwarded_items"][3]["content"], "中文&转发");
    assert_eq!(full["anchor"]["forwarded_items"][0]["filename"], "样例.pdf");
    assert!(!f
        .run(&["messages", "context", "--chat", PEER, "--local-id", "1"])?
        .status
        .success());
    let ctx = f.json(&[
        "messages",
        "context",
        "--chat",
        PEER,
        "--local-id",
        "1",
        "--source-shard",
        "message/message_1.db",
    ])?;
    assert_eq!(ctx["anchor"]["revoke_basis"], "system_text");
    assert_eq!(ctx["before"][0]["source_shard"], "message/message_0.db");
    let scan = f.json(&["messages", "revoked", "--no-index", "--with-meta"])?;
    assert_eq!(scan["notices"][0]["before"][0]["local_id"], 1);
    assert_eq!(scan["notices"][0]["after"][0]["server_id"], 7);
    assert_eq!(scan["notices"][0]["raw_type"], 10000);
    assert_eq!(
        f.json(&["messages", "search", "--type", "revoke"])?["messages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    f.json(&["index", "build", "--with-fts"])?;
    assert_eq!(scan, f.json(&["messages", "revoked", "--with-meta"])?);
    for (key, field) in [
        ("短", "content"),
        ("续中文", "content"),
        ("a%b", "content"),
        ("文&转", "forwarded"),
        ("公园", "meta"),
        ("privateMarker", "raw_xml"),
    ] {
        let hit = f.json(&["messages", "search", key, "--expand-forwarded"])?;
        let slow = f.json(&[
            "messages",
            "search",
            key,
            "--expand-forwarded",
            "--no-index",
        ])?;
        assert_eq!(hit["search_engine"], "fts_index");
        assert_eq!(slow["search_engine"], "shard_scan");
        assert_eq!(hit["messages"], slow["messages"]);
        assert_eq!(hit["messages"][0]["matched_field"], field);
        assert!(!hit["messages"][0]["matched_snippet"]
            .as_str()
            .unwrap()
            .contains("privateMarker"));
    }
    for key in ["privateMarker", "example.invalid"] {
        assert!(
            f.json(&["messages", "search", key, "--content-only"])?["messages"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    add(&a, PEER, 10, 6, 1, 1, "新消息")?;
    assert_eq!(
        f.json(&["messages", "search", "新消"])?["messages"][0]["server_id"],
        10
    );
    Ok(())
}

#[test]
fn audit_identity_decoding_and_accounting() -> Result<()> {
    let f = Fixture::new()?;
    let db = create(&f, 0)?;
    add(&db, PEER, 1, 1, 1, 2, "hi")?;
    add(&db, PEER, 2, 2, 1, 999, "bad")?;
    db.execute_batch(&format!(
        "UPDATE Msg_{:x} SET WCDB_CT_message_content=4 WHERE server_id=2",
        md5::compute(PEER)
    ))?;
    let page = f.json(&["messages", "list", "--chat", PEER])?;
    assert_eq!(page["messages"][1]["sender_role"], "unknown");
    assert_eq!(page["messages"][1]["decode_error"], true);
    assert!(page["messages"][0].get("decode_error").is_none());
    for cmd in ["stats", "report"] {
        let r = f.json(&[cmd, "--tz", "+08:00", "--since", "1970-01-01"])?;
        assert_eq!(r["since"], -28800);
        assert_eq!(r["decode_error_count"], 1);
        assert_eq!(r["unknown_sender"], 1);
        assert_eq!(
            r[if cmd == "stats" {
                "received_messages"
            } else {
                "received"
            }],
            1
        );
    }
    assert_eq!(f.json(&["relations", "awaiting"])?["count"], 0);
    for code in [1, 3, 4, 9] {
        add(
            &db,
            PEER,
            code + 5,
            code + 5,
            2000,
            1,
            &format!(
                "<wcpayinfo><paysubtype>{code}</paysubtype><feedesc>￥{code}</feedesc></wcpayinfo>"
            ),
        )?;
    }
    add(&db, PEER, 16, 16, 2001, 999, "<wcpayinfo/>")?;
    let r = f.json(&["extras", "money"])?;
    assert_eq!(r["initiated_amount_fen"], 100);
    assert_eq!(r["received_amount_fen"], 300);
    assert_eq!(r["refunded_amount_fen"], 400);
    assert_eq!(r["unknown_status_amount_fen"], 900);
    assert_eq!(r["unmerged_event_count"], 4);
    assert!(r["accounting_note"].is_string());
    assert_eq!(r["unknown_direction_count"], 1);
    assert_eq!(r["red_packet_received"], 0);
    add(&db, PEER, 17, 17, 6, 1, "<title>demo</title>")?;
    let files = f.json(&["extras", "files"])?;
    assert_eq!(files["unknown_size_count"], 1);
    assert_eq!(files["known_total_bytes"], 0);
    let err = f.run(&["messages", "list", "--chat", "无此会话"])?;
    assert!(!err.status.success());
    assert!(String::from_utf8_lossy(&err.stderr).contains("contacts_unreadable"));
    Ok(())
}

#[test]
fn audit_card_and_session_title() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("contact/contact.db",true,|db|{
 contacts(db)?;
 db.execute_batch("UPDATE contact SET remark=NULL WHERE username='demo@chatroom';UPDATE chat_room SET ext_buffer=x'0a130a0b777869645f667269656e64120443617264'")?;
 Ok(())
 })?;
    f.db("session/session.db",true,|db|{
 db.execute_batch("CREATE TABLE SessionNoContactInfoTable(username,session_title); INSERT INTO SessionNoContactInfoTable VALUES('demo@chatroom','临时群名')")?;Ok(())
 })?;
    assert_eq!(f.json(&["status"])?["key_state"], "first_time_no_keys");
    let reuse = f.run(&["keys", "--reuse-local"])?;
    let result: serde_json::Value = serde_json::from_slice(&reuse.stdout)?;
    assert_eq!(result[0]["key_state"], "first_time_no_keys");
    assert!(!result[0]["next_step"]
        .as_str()
        .unwrap()
        .contains("--reuse-local"));
    f.import()?;
    assert_eq!(f.json(&["status"])?["key_state"], "ready");
    add(&create(&f, 0)?, ROOM, 1, 1, 1, 2, "hi")?;
    assert_eq!(
        f.json(&["contacts", "search", "临时群名"])?[0]["username"],
        ROOM
    );
    let members = f.json(&["contacts", "members", "--chat", "临时群名"])?;
    assert!(members["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["group_display_name"] == "Card"));
    let page = f.json(&[
        "messages",
        "search",
        "--chat",
        "临时群名",
        "--sender",
        "Card",
    ])?;
    assert_eq!(page["messages"][0]["group_display_name"], "Card");
    let err = f.run(&["stats", "--chat", "无此会话"])?;
    assert!(!err.status.success());
    assert!(String::from_utf8_lossy(&err.stderr).contains("chat_not_found"));
    f.assert_readonly()
}

#[test]
#[cfg(unix)]
fn index_rejects_links_to_source() -> Result<()> {
    use std::os::unix::fs::symlink;
    let f = Fixture::new()?;
    drop(create(&f, 0)?);
    let source = f.root.join(ACCOUNT).join("db_storage/message/message_0.db");
    let bytes = fs::read(&source)?;
    let status = f.json(&["index", "status"])?;
    let path = Path::new(status["path"].as_str().unwrap());
    fs::create_dir_all(path.parent().unwrap())?;
    symlink(&source, path)?;
    for cmd in ["build", "clear"] {
        assert!(!f.run(&["index", cmd])?.status.success());
        assert_eq!(fs::read(&source)?, bytes);
    }
    Ok(())
}

const CHAT_RANKINGS: [&str; 5] = [
    "top_chats",
    "top_direct_chats",
    "top_group_chats",
    "top_sent_groups",
    "top_lurked_groups",
];

fn check_reply_totals(report: &Value) {
    for scope in ["direct_self", "other"] {
        let bins = &report["reply_buckets"][scope];
        let sum: u64 = ["under_1m", "m1_to_5", "m5_to_30", "m30_to_4h"]
            .iter()
            .map(|key| bins[key].as_u64().unwrap())
            .sum();
        assert_eq!(report[format!("{scope}_reply_sample_count")], sum);
    }
}

#[test]
fn report_local_year_and_rankings() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("contact/contact.db", true, contacts)?;
    f.import()?;
    let db = create(&f, 0)?;
    add(&db, PEER, 1, -28801, 1, 2, "outside")?;
    let body = "测试消息[破涕为笑][捂脸][捂脸]";
    add(&db, PEER, 2, -28800, 1, 2, body)?;
    add(&db, PEER, 3, -28680, 1, 1, body)?;
    add(&db, PEER, 0, 57600, 1, 1, body)?;
    add(&create(&f, 1)?, PEER, 3, -28680, 1, 1, body)?;
    let r = f.json(&["report", "--year", "1970", "--tz", "+08:00"])?;
    assert_eq!(r["total_messages"], 3);
    assert_eq!(r["longest_streak_days"], 2);
    assert_eq!(r["sent"], 2);
    assert_eq!(r["monthly"][0]["total"], 3);
    assert_eq!(r["heatmap"][3][0], 2);
    assert_eq!(r["night_owl_ratio"], 1.);
    assert_eq!(r["median_reply_minutes"], 2.);
    assert_eq!(r["direct_self_reply_median_minutes"], 2.);
    assert_eq!(r["self_reply_avg_minutes"], 2.);
    assert_eq!(r["other_reply_sample_count"], 0);
    assert!(r["other_reply_avg_minutes"].is_null());
    assert_eq!(r["sent_chars"], 2 * body.chars().count());
    assert_eq!(r["received_chars"], body.chars().count());
    check_reply_totals(&r);
    assert_eq!(r["send_ratio"], 2. / 3.);
    assert_eq!(r["peak_hour"], json!({"hour":0,"count":3}));
    assert_eq!(
        r["peak_weekday"],
        json!({"weekday":4,"label":"周四","count":2})
    );
    assert_eq!(
        r["peak_month"],
        json!({"month":"1970-01","total":3,"sent":2,"received":1,"unknown_sender":0})
    );
    assert_eq!(
        r["top_emojis"],
        json!([{"emoji":"[捂脸]","count":6},{"emoji":"[破涕为笑]","count":3}])
    );
    assert_eq!(
        r["top_chats"],
        json!([{"chat_username":PEER,"chat_name":"朋友",
        "count":3,"sent":2,"received":1,"unknown_sender":0,"is_group":false}])
    );
    assert_eq!(
        r["top_direct_chats"],
        json!([{"chat_username":PEER,"chat_name":"朋友",
        "count":3,"sent":2,"received":1}])
    );
    assert_eq!(r["by_type"], json!({"text":3}));
    assert!(r.as_object().unwrap().keys().all(|key| {
        !key.starts_with("top_")
            || matches!(key.as_str(), "top_emojis" | "top_sent_stickers")
            || CHAT_RANKINGS.contains(&key.as_str())
    }));
    assert!(r.get("out").is_none());
    let empty = f.json(&["report", "--year", "1971"])?;
    for field in [
        "peak_hour",
        "peak_weekday",
        "peak_month",
        "peak_sent_day",
        "quietest_day",
        "latest_sent_night",
    ] {
        assert_eq!(empty.get(field), Some(&json!(null)));
    }
    for key in CHAT_RANKINGS.into_iter().chain(["daily"]) {
        assert_eq!(empty[key], json!([]));
    }
    for key in ["sent_chars", "received_chars", "late_night_sent_days"] {
        assert_eq!(empty[key], 0);
    }
    check_reply_totals(&empty);
    assert_eq!(empty["send_ratio"], 0.);
    assert_eq!(empty["top_emojis"], json!([]));
    assert_eq!(empty["top_sent_stickers"], json!([]));
    assert_eq!(empty["sent_sticker_total"], 0);
    assert_eq!(empty["sent_sticker_unique"], 0);
    let chat = f.json(&["report", "--since", "0", "--chat", PEER])?;
    assert_eq!(chat["top_senders"][0]["count"], 1);
    assert_eq!(chat["sent_chars"], body.chars().count());
    assert_eq!(chat["received_chars"], 0);
    assert_eq!(chat["daily"][0]["sent"], 1);
    assert!(CHAT_RANKINGS.iter().all(|key| chat.get(key).is_none()));
    check_reply_totals(&chat);
    assert!(!f
        .run(&["report", "--year", "1970", "--until", "1"])?
        .status
        .success());
    let out = f.tmp.path().join("annual.html");
    let rejected = f.run(&["report", "--out", out.to_str().unwrap()])?;
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("--out"));
    assert!(!out.exists());
    f.assert_readonly()
}

#[test]
fn report_sent_stickers_use_only_self_and_valid_emoji_metadata() -> Result<()> {
    let f = Fixture::new()?;
    let a = create(&f, 0)?;
    let b = create(&f, 1)?;
    let xml = |id: &str| {
        format!(r#"<msg><emoji cdnurl="https://example.invalid/?token=hidden" md5="{id}" /></msg>"#)
    };
    let one = "a".repeat(32);
    let two = "b".repeat(32);
    add(&a, PEER, 1, 1, 47, 1, &xml(&one))?;
    add(&b, PEER, 1, 1, 47, 1, &xml(&one))?;
    add(&a, PEER, 2, 2, 47, 2, &xml(&one))?;
    add(&a, PEER, 3, 3, 47, 1, &xml(&"z".repeat(32)))?;
    add(&a, PEER, 4, 4, 47, 1, &xml("abc"))?;
    add(&a, PEER, 5, 5, 1, 1, &xml(&one))?;
    add(&a, PEER, 6, 6, 47, 1, &xml(&two.to_uppercase()))?;
    add(&b, ROOM, 7, 7, 47, 1, &xml(&two))?;
    for top in ["0", "1", "15"] {
        let r = f.json(&["report", "--top", top])?;
        assert_eq!(r["sent_sticker_total"], 3);
        assert_eq!(r["sent_sticker_unique"], 2);
        let expected = [json!({"md5":two,"count":2}), json!({"md5":one,"count":1})];
        assert_eq!(
            r["top_sent_stickers"],
            json!(&expected[..top.parse::<usize>()?.min(2)])
        );
        assert!(!r.to_string().contains("hidden"));
        assert!(!r.to_string().contains("https://"));
    }
    Ok(())
}

fn encrypted_sticker(plain: &[u8], key: [u8; 16]) -> Vec<u8> {
    use cbc::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
    let mut data = plain.to_vec();
    data.resize(plain.len() + 16, 0);
    cbc::Encryptor::<aes::Aes128>::new(&key.into(), &key.into())
        .encrypt_padded_mut::<Pkcs7>(&mut data, plain.len())
        .unwrap()
        .to_vec()
}

#[test]
fn extract_cbc_stickers_prefers_original_then_thumb_and_skips_wxgf() -> Result<()> {
    let f = Fixture::new()?;
    create(&f, 0)?;
    let kv = f.tmp.path().join("app_data/net/kvcomm");
    fs::create_dir_all(&kv)?;
    fs::write(kv.join("key_42_test.statistic"), [])?;
    fs::write(kv.join("key_99_test.statistic"), [])?;
    let clean = ACCOUNT.rsplit_once('_').unwrap().0;
    let key = md5::compute(format!("42{clean}EMOTICON")).0;
    let account = f.root.join(ACCOUNT);
    let month = account.join("cache/2026-01/Emoticon/aa");
    let persist = account.join("business/emoticon/Persist");
    let thumb = account.join("business/emoticon/Thumb");
    for dir in [&month, &persist, &thumb] {
        fs::create_dir_all(dir)?;
    }
    let [a, b, c] = ["a", "b", "c"].map(|s| s.repeat(32));
    let gif = b"GIF89a123456789;";
    let encrypted = encrypted_sticker(gif, key);
    fs::write(month.join(&a), &encrypted)?;
    for id in [&a, &b, &c] {
        fs::write(persist.join(id), encrypted_sticker(b"wxgfUnavailable", key))?;
    }
    for id in [&a, &b] {
        fs::write(thumb.join(id), encrypted_sticker(b"GIF89athumb;", key))?;
    }
    let out = f.tmp.path().join("out");
    let r = f.json(&[
        "emoji",
        "extract",
        "--md5",
        &format!("{a},{b},{c}"),
        "--out-dir",
        out.to_str().unwrap(),
        "--max-bytes",
        "16",
    ])?;
    assert_eq!(r["extracted"], 2);
    assert_eq!(r["items"][2]["status"], "failed");
    assert_eq!(fs::read_dir(&out)?.count(), 2);
    assert_eq!(fs::read(out.join(format!("{a}.gif")))?, gif);
    assert_eq!(fs::read(out.join(format!("{b}.gif")))?, b"GIF89athumb;");
    assert_eq!(fs::read(month.join(a))?, encrypted);
    Ok(())
}

#[test]
fn extract_cached_stickers_and_guard_output() -> Result<()> {
    let f = Fixture::new()?;
    create(&f, 0)?;
    let account = f.root.join(ACCOUNT);
    let month = account.join("cache/2026-11/Emoticon/aa");
    let persist = account.join("business/emoticon/Persist/bb");
    fs::create_dir_all(&month)?;
    fs::create_dir_all(&persist)?;
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|s| s.repeat(32));
    let gif = b"GIF89a1234;";
    fs::write(month.join(&a), gif)?;
    let encoded: Vec<_> = gif.iter().map(|b| b ^ 0x89).collect();
    let dat = persist.join(format!("{b}.dat"));
    fs::write(&dat, &encoded)?;
    fs::write(
        month.parent().unwrap().join(format!("{d}.png")),
        b"not a picture",
    )?;
    let out = f.tmp.path().join("out");
    let dir = out.to_str().unwrap();
    let r = f.json(&[
        "emoji",
        "extract",
        "--md5",
        &format!("{},{b}", a.to_uppercase()),
        "--md5",
        &format!("{c},{d},{a}"),
        "--out-dir",
        dir,
    ])?;
    assert_eq!(r["total_requested"], 4);
    assert_eq!(r["extracted"], 2);
    assert_eq!(r["missing"], 1);
    for (n, id) in [&a, &b].iter().enumerate() {
        let item = &r["items"][n];
        assert_eq!(item["status"], "ok");
        assert_eq!(item["source"], "local_cache");
        assert_eq!(item["mime"], "image/gif");
        assert_eq!(item["bytes"], gif.len());
        assert!(item["error"].is_null());
        assert_eq!(fs::read(out.join(format!("{id}.gif")))?, gif);
    }
    assert_eq!(r["items"][2]["status"], "missing");
    assert_eq!(r["items"][3]["status"], "failed");
    assert!(r["items"][3]["path"].is_null());
    assert_eq!(fs::read(dat)?, encoded);
    let small = f.tmp.path().join("small");
    let r = f.json(&[
        "emoji",
        "extract",
        "--md5",
        &a,
        "--out-dir",
        small.to_str().unwrap(),
        "--max-bytes",
        "10",
    ])?;
    assert_eq!(r["items"][0]["status"], "failed");
    assert_eq!(fs::read_dir(small)?.count(), 0);
    let forbidden = account.join("out");
    for (id, path) in [("bad", dir), (&a, forbidden.to_str().unwrap())] {
        assert!(!f
            .run(&["emoji", "extract", "--md5", id, "--out-dir", path])?
            .status
            .success());
    }
    #[cfg(unix)]
    {
        let link = out.join("redirect");
        std::os::unix::fs::symlink(&account, &link)?;
        assert!(!f
            .run(&[
                "emoji",
                "extract",
                "--md5",
                &a,
                "--out-dir",
                link.join("out").to_str().unwrap()
            ])?
            .status
            .success());
    }
    assert!(!forbidden.exists());
    Ok(())
}

#[test]
fn extract_stickers_rejects_non_cdn_database_urls() -> Result<()> {
    let mut f = Fixture::new()?;
    let id = "e".repeat(32);
    f.db("emoticon/emoticon.db", true, |db| {
        db.execute_batch("CREATE TABLE kNonStoreEmoticonTable(md5,cdn_url,thumb_url)")?;
        db.execute(
            "INSERT INTO kNonStoreEmoticonTable VALUES(?,?,?)",
            params![
                id,
                "http://127.0.0.1:1/hidden",
                "https://test.qq.com.invalid/hidden"
            ],
        )?;
        Ok(())
    })?;
    f.import()?;
    let out = f.tmp.path().join("out");
    let r = f.json(&[
        "emoji",
        "extract",
        "--md5",
        &id,
        "--out-dir",
        out.to_str().unwrap(),
        "--download",
    ])?;
    assert_eq!(r["missing"], 1);
    assert_eq!(r["items"][0]["status"], "missing");
    assert!(!r.to_string().contains("hidden"));
    assert_eq!(fs::read_dir(out)?.count(), 0);
    f.assert_readonly()
}

#[test]
fn report_daily_local_nights_and_unicode_without_rankings() -> Result<()> {
    let f = Fixture::new()?;
    let db = create(&f, 0)?;
    let midnight = -28800;
    let day = 86400;
    for (id, local, kind, sender, body) in [
        (1, 0, 1, 1, "中🙂e\u{301}"),
        (2, 17999, 1, 1, "<xml>skip</xml>"),
        (3, 18000, 1, 999, "unknown"),
        (4, 86399, 1, 2, "a\nb"),
        (5, day + 17940, 3, 1, "image"),
        (6, day + 18000, 1, 1, "<3"),
        (7, 2 * day + 17999, 1, 2, "<tag>"),
        (8, 4 * day, 1, 2, "🙂"),
    ] {
        add(&db, PEER, id, midnight + local, kind, sender, body)?;
    }
    let report = f.json(&["report", "--tz", "+08:00", "--top", "0"])?;
    assert_eq!(report["sent_chars"], 6);
    assert_eq!(report["received_chars"], 4);
    assert_eq!(
        report["daily"],
        json!([
            {"date":"1970-01-01","total":4,"sent":2,"received":1,"unknown_sender":1},
            {"date":"1970-01-02","total":2,"sent":2,"received":0},
            {"date":"1970-01-03","total":1,"sent":0,"received":1},
            {"date":"1970-01-05","total":1,"sent":0,"received":1}
        ])
    );
    assert_eq!(
        report["peak_sent_day"],
        json!({"date":"1970-01-01","count":2})
    );
    assert_eq!(
        report["quietest_day"],
        json!({"date":"1970-01-03","count":1})
    );
    assert_eq!(report["late_night_sent_days"], 2);
    assert_eq!(
        report["latest_sent_night"],
        json!({"date":"1970-01-01","time":"04:59","hour":4,"minute":59})
    );
    for key in CHAT_RANKINGS {
        assert_eq!(report[key], json!([]));
    }
    let after = f.json(&["report", "--tz", "+08:00", "--since", "1970-01-03"])?;
    assert_eq!(after["peak_sent_day"], Value::Null);
    assert_eq!(after["late_night_sent_days"], 0);
    assert_eq!(after["latest_sent_night"], Value::Null);
    f.assert_readonly()
}

#[test]
fn report_group_thresholds_and_independent_rankings() -> Result<()> {
    let f = Fixture::new()?;
    let db = create(&f, 0)?;
    for room in ["a@chatroom", "b@chatroom"] {
        db.execute("INSERT INTO Name2Id VALUES(?1)", [room])?;
        create_chat_table(&db, room)?;
    }
    for (chat, received, sent) in [
        (ROOM, 49, 4),
        ("a@chatroom", 50, 0),
        ("b@chatroom", 51, 1),
        (PEER, 2, 0),
        ("gh_demo", 3, 0),
        ("filehelper", 4, 0),
    ] {
        for id in 1..=received + sent {
            add(
                &db,
                chat,
                id,
                id,
                1,
                if id <= received { 2 } else { 1 },
                "x",
            )?;
        }
    }
    add(&db, ROOM, 54, 54, 1, 999, "x")?;
    let r = f.json(&["report", "--top", "2"])?;
    let first = &r["top_chats"][0];
    assert_eq!(first["chat_username"], ROOM);
    assert_eq!(first["is_group"], true);
    assert_eq!(first["count"], 54);
    assert_eq!(first["sent"], 4);
    assert_eq!(first["received"], 49);
    assert_eq!(first["unknown_sender"], 1);
    assert_eq!(r["top_direct_chats"].as_array().unwrap().len(), 1);
    assert_eq!(r["top_direct_chats"][0]["chat_username"], PEER);
    assert_eq!(r["top_group_chats"].as_array().unwrap().len(), 2);
    assert_eq!(r["top_group_chats"][0]["send_ratio"], 4. / 54.);
    assert_eq!(r["top_group_chats"][1]["count"], 52);
    assert_eq!(r["top_sent_groups"], r["top_group_chats"]);
    assert_eq!(r["top_lurked_groups"][0]["chat_username"], "a@chatroom");
    assert_eq!(r["top_lurked_groups"][0]["send_ratio"], 0.);
    assert_eq!(r["top_lurked_groups"][1]["chat_username"], "b@chatroom");
    assert_eq!(r["top_lurked_groups"][1]["send_ratio"], 1. / 52.);
    assert_eq!(r["direct_self_reply_sample_count"], 0);
    check_reply_totals(&r);
    f.assert_readonly()
}

#[test]
fn report_reply_buckets_follow_both_window_samples() -> Result<()> {
    let f = Fixture::new()?;
    let db = create(&f, 0)?;
    let mut t = 0;
    add(&db, PEER, 1, t, 1, 2, "x")?;
    let mut id = 1;
    for gap in [0, 59, 60, 299, 300, 1799, 1800, 14400, 14401] {
        for sender in [1, 2] {
            t += gap;
            id += 1;
            add(&db, PEER, id, t, 1, sender, "x")?;
        }
    }
    add(&db, ROOM, 1, 0, 1, 2, "x")?;
    add(&db, ROOM, 2, 1, 1, 1, "x")?;
    add(&db, ROOM, 3, 2, 1, 2, "x")?;
    let r = f.json(&["report"])?;
    assert_eq!(r["reply_excluded_gap_count"], 2);
    assert_eq!(
        r["reply_buckets"],
        json!({
            "direct_self":{"under_1m":2,"m1_to_5":2,"m5_to_30":2,"m30_to_4h":2},
            "other":{"under_1m":3,"m1_to_5":2,"m5_to_30":2,"m30_to_4h":2}
        })
    );
    check_reply_totals(&r);
    f.assert_readonly()
}

#[test]
fn extras_count_transactions_instead_of_events() -> Result<()> {
    let f = Fixture::new()?;
    let db = create(&f, 0)?;
    let other = create(&f, 1)?;
    for d in [&db, &other] {
        add(d,PEER,1,100,2000,1,"<appmsg><wcpayinfo><feedesc>￥12.01</feedesc><pay_memo>memo</pay_memo><transferid>A</transferid><paysubtype>1</paysubtype></wcpayinfo></appmsg>")?;
    }
    add(&db,PEER,2,200,2000,2,"<wcpayinfo><feedesc>￥12.01</feedesc><transferid>A</transferid><paysubtype>3</paysubtype></wcpayinfo>")?;
    add(
        &db,
        PEER,
        3,
        300,
        49,
        2,
        "<appmsg><type>2001</type><wcpayinfo><sendertitle>红包</sendertitle></wcpayinfo></appmsg>",
    )?;
    let r = f.json(&["extras", "money", "--chat", PEER, "--chat", ROOM])?;
    assert_eq!(r["event_count"], 3);
    assert_eq!(r["count"], 2);
    assert_eq!(r["amount_known_count"], 1);
    assert_eq!(r["amount_unknown_count"], 0);
    assert_eq!(r["red_packet_received"], 1);
    assert_eq!(r["red_packet_amount_unknown_ratio"], 1.);
    assert_eq!(r["by_month"][0]["received_amount_fen"], 1201);
    assert_eq!(r["details"][1]["events"][1]["event"], "received");
    assert_eq!(r["details"][1]["pay_memo"], "memo");
    add(
        &db,
        PEER,
        4,
        400,
        6,
        1,
        "<title>abc.PDF</title><appattach><totallen>540</totallen></appattach>",
    )?;
    add(&db, PEER, 5, 500, 19, 2, "<title>记录</title>")?;
    let files = f.json(&["extras", "files"])?;
    assert_eq!(files["chat_history_cards"], 1);
    assert_eq!(files["by_ext"][0]["fileext"], "pdf");
    assert_eq!(files["known_total_bytes"], 540);
    add(&db,PEER,6,600,36,2,"<appmsg><weappinfo><username>test@app</username></weappinfo><sourcedisplayname>小程序</sourcedisplayname></appmsg><appinfo><appname>Example</appname></appinfo>")?;
    add(
        &db,
        PEER,
        7,
        700,
        33,
        1,
        "<sourcedisplayname>Example</sourcedisplayname>",
    )?;
    add(
        &db,
        PEER,
        8,
        800,
        33,
        1,
        "<sourcedisplayname>小程序</sourcedisplayname>",
    )?;
    let mini = f.json(&["extras", "mini", "--limit", "1"])?;
    assert_eq!(mini["by_app"][0]["count"], 2);
    assert_eq!(mini["details"].as_array().unwrap().len(), 1);
    Ok(())
}

#[test]
fn gaps_and_chat_scoped_identity() -> Result<()> {
    let f = Fixture::new()?;
    let db = create(&f, 0)?;
    let other = create(&f, 1)?;
    for (id, t, sender) in [(1, 0, 1), (2, 14400, 2), (3, 28801, 1)] {
        add(&db, PEER, id, t, 1, sender, "text")?;
    }
    for shard in [&db, &other] {
        add(shard, ROOM, 1, 0, 1, 1, "copy")?;
        add(shard, ROOM, 0, 1, 1, 1, "local")?;
    }
    let r = f.json(&["report"])?;
    assert_eq!(r["total_messages"], 6);
    assert_eq!(f.json(&["stats"])?["total_messages"], 6);
    assert_eq!(
        f.json(&["messages", "list", "--chat", ROOM])?["messages"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let bonds = f.json(&["relations", "bonds", "--as-of", "29000"])?;
    for data in [&r, &bonds["items"][0]] {
        assert_eq!(data["reply_sample_count"], 1);
        assert_eq!(data["reply_excluded_gap_count"], 1);
        assert_eq!(data["median_reply_minutes"], 240.);
    }
    Ok(())
}

#[test]
fn unknown_direction_and_unnamed_app() -> Result<()> {
    let f = Fixture::new()?;
    let db = create(&f, 0)?;
    for code in [3, 8, 9, 10] {
        add(&db,PEER,code,code,2000,1,&format!("<wcpayinfo><feedesc>￥1</feedesc><transferid>X</transferid><paysubtype>{code}</paysubtype></wcpayinfo>"))?;
    }
    let r = f.json(&["extras", "money"])?;
    assert_eq!(r["direction_unknown_count"], 1);
    assert_eq!(r["red_packet_amount_unknown_ratio"], 0.);
    assert_eq!(r["sent"], 0);
    assert_eq!(r["received"], 0);
    assert_eq!(r["details"][0]["direction"], "unknown");
    assert_eq!(r["details"][0]["events"][3]["event"], "subtype_10");
    add(
        &db,
        PEER,
        12,
        12,
        2000,
        2,
        "<wcpayinfo><transferid>X</transferid><paysubtype>1</paysubtype></wcpayinfo>",
    )?;
    let r = f.json(&["extras", "money"])?;
    assert_eq!(r["details"][0]["direction"], "received");
    assert_eq!(r["initiated_amount_fen"], 100);
    add(
        &db,
        PEER,
        13,
        13,
        33,
        1,
        "<weappinfo><username>x@app</username></weappinfo>",
    )?;
    add(
        &db,
        PEER,
        14,
        14,
        33,
        1,
        "<appmsg><sourcedisplayname>小程序</sourcedisplayname></appmsg>",
    )?;
    let mini = f.json(&["extras", "mini"])?;
    assert_eq!(mini["unknown_count"], 1);
    assert_eq!(mini["recognized_count"], 1);
    assert_eq!(mini["details"][1]["app_name"], "unknown");
    assert_eq!(mini["details"][1]["app_username"], "x@app");
    assert_eq!(mini["details"][0]["app_name"], "小程序");
    Ok(())
}

#[test]
fn relations_at_fixed_cutoff() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("contact/contact.db", true, |db| {
        contacts(db)?;
        db.execute(
            "UPDATE contact SET chat_room_notify=0 WHERE username=?",
            [ROOM],
        )?;
        Ok(())
    })?;
    f.import()?;
    let db = create(&f, 0)?;
    add(&db, PEER, 1, 100, 1, 1, "明天整理一下")?;
    add(&db, PEER, 2, 101, 1, 2, "done")?;
    add(&db, PEER, 3, 102, 3, 1, "")?;
    add(&db, PEER, 4, 103, 1, 1, "I'll send it")?;
    add(&db, PEER, 5, 104, 1, 2, "方便吗？")?;
    add(&db, PEER, 6, 105, 10000, 1, "system")?;
    add(&db, PEER, 7, 106, 10002, 1, "notice")?;
    add(&db, PEER, 8, 3705, 1, 1, "done")?;
    for (id, chat) in [(9, ROOM), (10, "gh_demo"), (11, "filehelper")] {
        add(&db, chat, id, 104, 1, 2, "请确认")?;
    }
    let list = f.json(&[
        "relations",
        "awaiting",
        "--as-of",
        "3704",
        "--include-groups",
        "--notification-layout",
        "macos",
    ])?;
    assert_eq!(
        f.json(&[
            "relations",
            "awaiting",
            "--as-of",
            "3704",
            "--include-groups"
        ])?["count"],
        2
    );
    assert_eq!(list["count"], 1);
    assert_eq!(list["items"][0]["waiting_hours"], 1.);
    assert_eq!(list["items"][0]["snippet"], "方便吗？");
    assert_eq!(list["items"][0]["sender_role"], "other");
    assert_eq!(
        f.json(&[
            "relations",
            "awaiting",
            "--as-of",
            "3704",
            "--include-groups",
            "--include-muted"
        ])?["count"],
        2
    );
    let bonds = f.json(&[
        "relations",
        "bonds",
        "--as-of",
        "86503",
        "--recent-days",
        "1",
        "--baseline-days",
        "1",
    ])?;
    assert_eq!(bonds["items"][0]["recent_count"], 3);
    assert_eq!(bonds["items"][0]["baseline_count"], 3);
    assert_eq!(bonds["items"][0]["change_ratio"], 0.0);
    assert_eq!(bonds["items"][0]["sample_size"], 6);
    let filtered = f.json(&["relations", "bonds", "--include-groups", "--as-of", "3704"])?;
    assert_eq!(filtered["filtered_low_volume_count"], 1);
    let all = f.json(&[
        "relations",
        "bonds",
        "--include-groups",
        "--min-messages",
        "1",
        "--as-of",
        "3704",
    ])?;
    assert!(all["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["recent_distribution"]["sent"] == 0));
    add(&db, ROOM, 15, 105, 1, 2, "收到")?;
    let waiting = f.json(&[
        "relations",
        "awaiting",
        "--include-groups",
        "--notification-layout",
        "unknown",
        "--as-of",
        "3704",
    ])?;
    assert_eq!(waiting["count"], 2);
    assert_eq!(waiting["mute_unknown_count"], 2);
    add(&db, ROOM, 16, 165, 1, 1, "回复")?;
    let report = f.json(&["report", "--until", "3704"])?;
    assert_eq!(report["direct_self_reply_sample_count"], 1);
    assert_eq!(report["self_reply_sample_count"], 2);
    assert_eq!(report["other_reply_sample_count"], 2);
    assert_eq!(report["direct_self_reply_avg_minutes"], 1. / 60.);
    assert_eq!(report["self_reply_median_minutes"], 61. / 120.);
    f.assert_readonly()
}

#[test]
fn terminal_summaries_and_limit_warnings() -> Result<()> {
    let f = Fixture::new()?;
    let db = create(&f, 0)?;
    add(&db, PEER, 1, 100, 1, 2, "讨论计划[微笑]")?;
    for (cmd, title) in [
        ("report --tz UTC", "聊天报告"),
        ("extras money", "转账与红包"),
        ("extras files", "文件"),
        ("extras mini", "小程序"),
        ("relations awaiting", "待回复"),
        ("relations bonds", "互动趋势"),
        ("index status", "未建立"),
        ("index build", "已建立"),
        ("index clear", "已清除"),
        ("media key status", "未保存"),
    ] {
        let output = super::wave2::cli(&f)
            .args(cmd.split_whitespace())
            .output()?;
        assert!(
            output.status.success(),
            "{cmd}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout)?;
        assert!(text.contains(title) && !text.contains('{'), "{cmd}: {text}");
        if cmd.starts_with("report") {
            assert!(text.contains("排名") && !text.contains("讨论"));
            assert!(text.contains("文本字数") && text.contains("收到 8"));
            assert!(text.contains("消息最多的私聊") && text.contains("私聊本人回复（次）"));
            assert!(text.contains("[微笑]") && text.contains("00:00") && text.contains("周四"));
        }
    }
    for args in [
        vec!["list", "--chat", PEER],
        vec!["search", "讨论"],
        vec!["revoked"],
    ] {
        let output = super::wave2::cli(&f)
            .arg("messages")
            .args(args)
            .args(["--limit", "501"])
            .output()?;
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("超过上限"));
    }
    Ok(())
}

#[test]
fn empty_scope_never_reports_ready() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("contact/contact.db", false, contacts)?;
    let status = f.json(&["status", "--scope", "emoji"])?;
    assert_eq!(status["coverage"]["total"], 0);
    assert_eq!(status["key_state"], "no_databases");
    let sync = f.run(&["keys", "sync", "--scope", "emoji", "--reuse-local"])?;
    let rows: Value = serde_json::from_slice(&sync.stdout)?;
    assert_eq!(rows[0]["key_state"], status["key_state"]);
    assert_eq!(rows[0]["selected"], 0);
    assert!(!rows[0]["next_step"].as_str().unwrap().contains("keys sync"));
    f.assert_readonly()
}

#[test]
fn unsuccessful_sync_does_not_claim_records_saved() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("contact/contact.db", false, contacts)?;
    let output = f.run(&["keys", "sync", "--reuse-local"])?;
    assert!(!output.status.success());
    let rows: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(rows[0]["captured"], 0);
    assert_eq!(rows[0]["pending"], 1);
    assert_eq!(rows[0]["key_state"], "first_time_no_keys");
    let err = String::from_utf8(output.stderr)?;
    assert!(!err.contains("已保存"));
    assert!(err.contains("1 个数据库"));
    assert!(!err.contains(ACCOUNT));
    f.assert_readonly()
}

#[test]
fn audit_partial_and_expired_keys() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("contact/contact.db", true, contacts)?;
    f.db("session/session.db", false, |db| {
        db.execute_batch("CREATE TABLE SessionTable(username)")?;
        Ok(())
    })?;
    f.import()?;
    assert_eq!(f.json(&["status"])?["key_state"], "partial_missing_keys");
    assert_eq!(
        f.json(&["keys", "status", "--scope", "all"])?[0]["key_state"],
        "partial_missing_keys"
    );
    // 模拟同一路径上的数据库更换了盐值。
    f.db("contact/contact.db", false, contacts)?;
    assert_eq!(f.json(&["status"])?["key_state"], "all_keys_expired");
    let output = f.run(&["keys", "sync", "--reuse-local"])?;
    let r: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(r[0]["key_state"], "all_keys_expired");
    assert!(!r[0]["next_step"]
        .as_str()
        .unwrap()
        .contains("--reuse-local"));
    f.assert_readonly()
}
