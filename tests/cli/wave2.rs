use super::{contacts, messages, Fixture, ACCOUNT, ROOM};
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    process::{Child, Command, Stdio},
    time::Duration,
};

pub(super) fn standalone(f: &Fixture) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_wxkit"));
    c.env("HOME", &f.user)
        .env("NO_PROXY", "127.0.0.1")
        .env("no_proxy", "127.0.0.1")
        .env("USERPROFILE", &f.user)
        .env("XDG_DATA_HOME", f.user.join("data"))
        .env("XDG_CACHE_HOME", f.user.join("cache"))
        .env("LOCALAPPDATA", f.user.join("local"))
        .env_remove("WXKIT_HTTP_TOKEN")
        .env_remove("WXKIT_IMAGE_AES_KEY")
        .arg("--wechat-data-dir")
        .arg(&f.root)
        .arg("--no-interactive");
    c
}

pub(super) fn cli(f: &Fixture) -> Command {
    let mut c = standalone(f);
    c.args(["--wxid", ACCOUNT]);
    c
}

fn database(f: &Fixture) -> Result<Connection> {
    let dir = f.root.join(ACCOUNT).join("db_storage/message");
    fs::create_dir_all(&dir)?;
    let db = Connection::open(dir.join("message_0.db"))?;
    messages(&db, 2)?;
    db.execute_batch("pragma journal_mode=WAL;")?;
    Ok(db)
}

fn add(db: &Connection, id: i64, text: &str) -> Result<()> {
    db.execute(&format!("INSERT INTO Msg_{:x}(local_id,server_id,local_type,sort_seq,real_sender_id,create_time,message_content) VALUES(?1,?1,1,151,7,151,?2)",md5::compute(ROOM)),rusqlite::params![id,text])?;
    Ok(())
}

#[test]
fn export_guards_and_gc_overflow() -> Result<()> {
    let f = Fixture::new()?;
    let _db = database(&f)?;
    let out = f.tmp.path().join("existing");
    fs::write(&out, "keep")?;
    let mut args = vec![
        "messages",
        "export",
        "--chat",
        ROOM,
        "--format",
        "jsonl",
        "--out",
        out.to_str().unwrap(),
        "--no-overwrite",
    ];
    assert!(!f.run(&args)?.status.success());
    args.pop();
    args.extend(["--incremental", "--append"]);
    assert!(String::from_utf8_lossy(&f.run(&args)?.stderr).contains("--reset-checkpoint"));
    assert_eq!(fs::read_to_string(&out)?, "keep");
    args.extend(["--since", "1", "--until", "200", "--reset-checkpoint"]);
    f.json(&args)?;
    args.pop();
    args[11] = "01";
    assert_eq!(f.json(&args)?["exported"], 0);
    for (index, value) in [(11, "0"), (13, "201")] {
        let mut changed = args.clone();
        changed[index] = value;
        let result = f.run(&changed)?;
        assert!(
            !result.status.success()
                && String::from_utf8_lossy(&result.stderr).contains("--reset-checkpoint")
        );
    }
    let gc = f.run(&[
        "clean",
        "gc",
        "--older-than",
        "18446744073709551615w",
        "--force",
    ])?;
    assert!(!gc.status.success() && String::from_utf8_lossy(&gc.stderr).contains("溢出"));
    Ok(())
}

#[test]
fn incremental_reset_same_second_and_escaping() -> Result<()> {
    let f = Fixture::new()?;
    let db = database(&f)?;
    let out = f.tmp.path().join("out.jsonl");
    let mut args = vec![
        "messages",
        "export",
        "--chat",
        ROOM,
        "--format",
        "jsonl",
        "--out",
        out.to_str().unwrap(),
        "--state",
        "test",
        "--incremental",
        "--append",
    ];
    assert_eq!(f.json(&args)?["exported"], 3);
    add(&db, 501, "<script>alert(1)</script>")?;
    let r = f.json(&args)?;
    assert_eq!(r["exported"], 1);
    assert_eq!(r["checkpoint_updated"], true);
    let bytes = fs::read(&out)?;
    assert_eq!(f.json(&args)?["exported"], 0);
    assert_eq!(fs::read(&out)?, bytes);
    add(&db, 502, "same time")?;
    assert_eq!(f.json(&args)?["exported_total"], 5);
    assert_eq!(fs::read_to_string(&out)?.lines().count(), 5);
    args.push("--reset-checkpoint");
    assert_eq!(f.json(&args)?["exported"], 5);
    assert_eq!(fs::read_to_string(&out)?.lines().count(), 5);
    args[5] = "html";
    let refused = f.run(&args)?;
    assert!(
        !refused.status.success()
            && String::from_utf8_lossy(&refused.stderr).contains("完整单文件")
    );
    f.json(&args[..8])?;
    let page = fs::read_to_string(&out)?;
    assert!(
        page.contains("setTimeout(filter,120)")
            && page.matches("textContent.toLowerCase()").count() == 1
    );
    assert!(
        page.contains("&lt;script&gt;alert(1)&lt;/script&gt;") && !page.contains("<script>alert")
    );
    for part in [
        "class=\"self\"",
        "class=\"other\"",
        "class=\"bubble\"",
        "1970-01-01",
        "id=\"search\"",
        "id=\"sender\"",
        "</html>",
    ] {
        assert!(page.contains(part), "{part}");
    }
    args[5] = "jsonl";
    args[9] = "../escape";
    assert!(!f.run(&args)?.status.success());
    Ok(())
}

#[test]
fn shard_cursor_and_output_integrity() -> Result<()> {
    let mut f = Fixture::new()?;
    let db = database(&f)?;
    let table = format!("Msg_{:x}", md5::compute(ROOM));
    db.execute_batch(&format!("DELETE FROM {table};"))?;
    let insert = |local, server| {
        db.execute(&format!("INSERT INTO {table}(local_id,server_id,local_type,sort_seq,real_sender_id,create_time,message_content) VALUES(?,?,1,7,7,151,'test')"),[local,server])
    };
    insert(1, 200)?;
    let out = f.tmp.path().join("data.jsonl");
    let mut args = [
        "messages",
        "export",
        "--chat",
        ROOM,
        "--format",
        "jsonl",
        "--out",
        out.to_str().unwrap(),
        "--state",
        "cursor",
        "--incremental",
        "--append",
    ];
    let watch = ["watch", "--chat", ROOM, "--once"];
    assert!(f.run(&watch)?.stdout.is_empty());
    assert_eq!(f.json(&args)?["exported"], 1);
    insert(2, 100)?;
    assert_eq!(f.json(&args)?["exported"], 1);
    let same = f.json(&args)?;
    assert_eq!(same["incremental_mode"], "append_only");
    assert_eq!(same["exported"], 0);
    let data = fs::read_to_string(&out)?;
    assert!(serde_json::from_str::<Value>(data.lines().next().unwrap())?["timestamp"].is_string());
    for row in [
        serde_json::from_slice::<Value>(&f.run(&watch)?.stdout)?["message"].clone(),
        serde_json::from_str(data.lines().last().unwrap())?,
    ] {
        assert_eq!(row["local_id"], 2);
        assert_eq!(row["server_id"], 100);
    }
    assert!(f
        .run(&["watch", "--chat", "wxid_friend", "--once"])?
        .stdout
        .is_empty());
    assert!(!f
        .run(&["watch", "--since", "0", "--once"])?
        .status
        .success());
    assert!(!f.run(&args[..11])?.status.success());
    for format in ["txt", "jsonl"] {
        args[5] = format;
        let mut flags = args[..8].to_vec();
        flags.push("--with-media");
        assert!(!f.run(&flags)?.status.success());
    }
    args[5] = "md";
    assert!(!f.run(&args)?.status.success());
    args[5] = "jsonl";
    let other = f.tmp.path().join("other.jsonl");
    args[7] = other.to_str().unwrap();
    assert!(!f.run(&args)?.status.success());
    assert!(!other.exists());
    args[7] = out.to_str().unwrap();
    let moved = f.tmp.path().join("other-source");
    let source = std::mem::replace(&mut f.root, moved);
    fs::create_dir_all(f.root.join(ACCOUNT).join("db_storage"))?;
    for cmd in [args.as_slice(), watch.as_slice()] {
        let error = f.run(cmd)?;
        assert!(
            !error.status.success() && String::from_utf8_lossy(&error.stderr).contains("数据源")
        );
    }
    f.root = source;
    fs::write(&out, "x".repeat(data.len()))?;
    for _ in 0..2 {
        let failed = f.run(&args)?;
        assert!(
            !failed.status.success()
                && String::from_utf8_lossy(&failed.stderr).contains("--reset-checkpoint")
        );
        if out.exists() {
            fs::remove_file(&out)?;
        }
    }
    Ok(())
}

#[test]
fn local_image_and_missing() -> Result<()> {
    let mut f = Fixture::new()?;
    let db = database(&f)?;
    db.execute_batch(&format!("INSERT INTO Msg_{:x}(local_id,server_id,local_type,sort_seq,real_sender_id,create_time,message_content) VALUES(9,999,3,100,7,120,'image'),(10,1000,3,101,7,121,'image')",md5::compute(ROOM)))?;
    let failed_out = f.tmp.path().join("missing.md");
    let media_args = [
        "messages",
        "export",
        "--chat",
        ROOM,
        "--format",
        "md",
        "--with-media",
        "--out",
        failed_out.to_str().unwrap(),
    ];
    assert_eq!(f.json(&media_args)?["media_db_unavailable"], 2);
    let hash = "0123456789abcdef0123456789abcdef";
    f.db("message/message_resource.db",true,|db|{
        db.execute_batch("CREATE TABLE ChatName2Id(user_name);
            INSERT INTO ChatName2Id VALUES ('demo@chatroom');
            CREATE TABLE MessageResourceInfo(message_id,chat_id,message_local_id,message_svr_id,message_create_time,packed_info);
            CREATE TABLE MessageResourceDetail(message_id,size,packed_info);")?;
        db.execute("INSERT INTO MessageResourceInfo VALUES(10,1,9,999,120,?)",[[&[0x12,0x22,0x0a,0x20],hash.as_bytes()].concat()])?;
        Ok(())
    })?;
    let src = f.root.join(ACCOUNT).join(format!(
        "msg/attach/{:x}/2026-11/Img/{hash}.dat",
        md5::compute(ROOM)
    ));
    fs::create_dir_all(src.parent().unwrap())?;
    fs::write(
        &src,
        b"GIF89ademo;".iter().map(|c| c ^ 119).collect::<Vec<u8>>(),
    )?;
    f.import()?;
    for format in ["html", "md"] {
        let out = f.tmp.path().join(format!("chat #.{format}"));
        let r = f.json(&[
            "messages",
            "export",
            "--chat",
            ROOM,
            "--format",
            format,
            "--with-media",
            "--out",
            out.to_str().unwrap(),
        ])?;
        assert_eq!(r["media_exported"], 1);
        assert_eq!(r["media_missing"], 1);
        assert_eq!(r["media_missing_file"], 1);
        let page = fs::read_to_string(&out)?;
        assert!(page.contains(if format == "html" {
            "<img src=\"chat%20%23_assets/"
        } else {
            "![图片](chat%20%23_assets/"
        }));
        let file = fs::read_dir(f.tmp.path().join("chat #_assets"))?
            .next()
            .unwrap()?;
        assert_eq!(fs::read(file.path())?, b"GIF89ademo;");
    }
    for (bytes, key) in [
        (
            b"\x07\x08V2\x08\x07abcdefghijk".as_slice(),
            "media_missing_key",
        ),
        (b"bad".as_slice(), "media_decode_errors"),
    ] {
        fs::write(&src, bytes)?;
        let output = cli(&f).arg("--json").args(media_args).output()?;
        assert_eq!(serde_json::from_slice::<Value>(&output.stdout)?[key], 1);
    }
    f.assert_readonly()
}

#[test]
fn watch_baseline_peek_and_resume() -> Result<()> {
    let f = Fixture::new()?;
    let db = database(&f)?;
    let watch = |flags: &[&str]| -> Result<String> {
        let result = cli(&f)
            .args(["watch", "--chat", ROOM])
            .args(flags)
            .output()?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        Ok(String::from_utf8(result.stdout)?)
    };
    assert!(watch(&["--once"])?.is_empty());
    add(&db, 502, "second")?;
    add(&db, 501, "first")?;
    let peek = watch(&["--peek", "--once", "--format", "sse"])?;
    assert!(peek.contains("event: message\ndata: ") && peek.find("first") < peek.find("second"));
    let v: Value = serde_json::from_str(&watch(&["--max-events", "1", "--timeout-secs", "3"])?)?;
    assert_eq!(v["event"], "message");
    assert_eq!(v["message"]["server_id"], 501);
    assert!(watch(&["--once", "--format", "text"])?.contains("second"));
    assert!(watch(&["--once"])?.is_empty());
    assert!(watch(&["--timeout-secs", "1", "--interval-ms", "200"])?.is_empty());
    assert_eq!(
        watch(&["--state", "history", "--since", "151", "--once"])?
            .lines()
            .count(),
        2
    );
    Ok(())
}

#[test]
fn watch_webhook_failure_and_shard_duplicate() -> Result<()> {
    let f = Fixture::new()?;
    let db = database(&f)?;
    add(&db, 510, "webhook")?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/events", listener.local_addr()?);
    let server = std::thread::spawn(move || -> Result<Value> {
        let (mut s, _) = listener.accept()?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut r = BufReader::new(&s);
        let mut header = String::new();
        while !header.ends_with("\r\n\r\n") && r.read_line(&mut header)? > 0 {}
        assert!(header.starts_with("POST /events "));
        let n = header
            .to_lowercase()
            .lines()
            .find_map(|l| l.strip_prefix("content-length: "))
            .context("content-length")?
            .parse::<usize>()?;
        let mut bytes = vec![0; n];
        r.read_exact(&mut bytes)?;
        s.write_all(b"HTTP/1.1 302 Found\r\nLocation: /redirect\r\nContent-Length: 0\r\n\r\n")?;
        Ok(serde_json::from_slice(&bytes)?)
    });
    let result = cli(&f)
        .args([
            "watch",
            "--chat",
            ROOM,
            "--since",
            "151",
            "--once",
            "--webhook",
            &url,
        ])
        .output()?;
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("webhook 推送失败：HTTP 302"));
    assert_eq!(server.join().unwrap()?["message"]["server_id"], 510);
    let other = Connection::open(f.root.join(ACCOUNT).join("db_storage/message/message_1.db"))?;
    messages(&other, 2)?;
    add(&other, 510, "duplicate")?;
    other.execute_batch(&format!(
        "UPDATE Msg_{:x} SET local_id=600 WHERE server_id=510",
        md5::compute(ROOM)
    ))?;
    let result = f.run(&["watch", "--chat", ROOM, "--once"])?;
    assert!(result.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout)?["message"]["server_id"],
        510
    );
    assert!(f
        .run(&["watch", "--chat", ROOM, "--once"])?
        .stdout
        .is_empty());
    Ok(())
}

#[test]
fn watch_catches_live_wal_change() -> Result<()> {
    let f = Fixture::new()?;
    let db = database(&f)?;
    let mut child = Service(
        cli(&f)
            .args([
                "watch",
                "--chat",
                ROOM,
                "--since",
                "103",
                "--interval-ms",
                "200",
                "--timeout-secs",
                "5",
                "--max-events",
                "2",
            ])
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let mut lines = BufReader::new(child.0.stdout.take().unwrap()).lines();
    let first: Value = serde_json::from_str(&lines.next().context("first")??)?;
    assert_eq!(first["message"]["server_id"], 103);
    add(&db, 700, "live")?;
    let second: Value = serde_json::from_str(&lines.next().context("second")??)?;
    assert_eq!(second["message"]["server_id"], 700);
    assert!(child.0.wait()?.success());
    assert!(f
        .run(&["watch", "--once", "--chat", ROOM])?
        .stdout
        .is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn voice_pipeline() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut f = Fixture::new()?;
    f.db("message/media_2.db", true, |db| {
        db.execute_batch(
            "CREATE TABLE Name2Id(user_name); INSERT INTO Name2Id VALUES('demo@chatroom');
         CREATE TABLE VoiceInfo(chat_name_id,create_time,local_id,svr_id,voice_data,data_index);",
        )?;
        db.execute(
            "INSERT INTO VoiceInfo VALUES(1,100,4,444,?,0)",
            [b"\x02#!SILK_V3abc".as_slice()],
        )?;
        Ok(())
    })?;
    f.import()?;
    let script = |name: &str, body: &str| -> Result<String> {
        let path = f.tmp.path().join(name);
        fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n"))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        Ok(format!("'{}'", path.display()))
    };
    let decoder = script(
        "mock decoder",
        r##"test "$(cat "$1")" = "#!SILK_V3abc"
printf 'RIFF1234WAVEtest' > "$2""##,
    )? + " {input} {output}";
    let asr = script(
        "asr",
        r#"test "$(cat "$1")" = RIFF1234WAVEtest
printf '语音%s' "$2""#,
    )? + " {input} {language}";
    let dir = f.tmp.path().join("export");
    let mut export = vec![
        "voice",
        "export",
        "--chat",
        ROOM,
        "--server-id",
        "444",
        "--out",
        dir.to_str().unwrap(),
    ];
    let rows = f.json(&export)?;
    assert_eq!(f.json(&["voice", "status"])?["total"], 1);
    let batch = f.json(&[
        "voice",
        "export",
        "--out",
        dir.to_str().unwrap(),
        "--chat",
        ROOM,
    ])?;
    assert_eq!(batch["skipped"], 1);
    let broken = script("broken", "echo 'bad audio' >&2; exit 1")? + " {input} {output}";
    let batch = f.json(&[
        "voice",
        "export",
        "--out",
        dir.to_str().unwrap(),
        "--chat",
        ROOM,
        "--decode-wav",
        "--decoder-cmd",
        &broken,
    ])?;
    assert_eq!(batch["failed"], 1);
    assert!(batch["items"][0]["error"]
        .as_str()
        .unwrap()
        .contains("bad audio"));
    assert_eq!(rows[0]["format"], "silk_wechat");
    assert_eq!(
        fs::read(rows[0]["path"].as_str().unwrap())?,
        b"#!SILK_V3abc"
    );
    export.push("--decode-wav");
    let fail = cli(&f).args(&export).env("PATH", "").output()?;
    assert!(String::from_utf8_lossy(&fail.stderr).contains("SILK v3"));
    assert!(
        !fail.status.success() && String::from_utf8_lossy(&fail.stderr).contains("--decoder-cmd")
    );
    export.extend(["--decoder-cmd", &decoder]);
    assert_eq!(
        fs::read(f.json(&export)?[0]["path"].as_str().unwrap())?,
        b"RIFF1234WAVEtest"
    );
    export[7] = f.root.to_str().unwrap();
    assert!(!f.run(&export)?.status.success());
    let mut transcribe = vec![
        "voice",
        "transcribe",
        "--chat",
        ROOM,
        "--local-id",
        "4",
        "--decoder-cmd",
        &decoder,
    ];
    let fail = cli(&f).args(&transcribe).env("PATH", "").output()?;
    assert!(!fail.status.success() && String::from_utf8_lossy(&fail.stderr).contains("--asr-cmd"));
    transcribe.extend(["--backend", "custom", "--asr-cmd", &asr]);
    let v = f.json(&transcribe)?;
    assert_eq!(v[0]["text"], "语音zh");
    assert_eq!(v[0]["cached"], false);
    assert_eq!(f.json(&transcribe)?[0]["cached"], true);
    let model = f.tmp.path().join("model");
    fs::write(&model, b"first")?;
    transcribe.extend(["--model", model.to_str().unwrap()]);
    assert_eq!(f.json(&transcribe)?[0]["cached"], false);
    assert_eq!(f.json(&transcribe)?[0]["cached"], true);
    fs::write(&model, b"second")?;
    assert_eq!(f.json(&transcribe)?[0]["cached"], false);
    let changed = format!("{decoder} extra");
    transcribe[7] = &changed;
    assert_eq!(f.json(&transcribe)?[0]["cached"], false);
    transcribe.push("--no-cache");
    assert_eq!(f.json(&transcribe)?[0]["cached"], false);
    transcribe.pop();
    let slow = script(
        "slow",
        r#"echo $ > "$MARKER"
exec sleep 30"#,
    )?;
    let base = if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else {
        "data"
    };
    let lock = f
        .user
        .join(base)
        .join("wxkit/voice-asr-cache")
        .join(format!("{ACCOUNT}.lock"));
    for pos in [7, 11] {
        let mut args = transcribe.clone();
        args[pos] = &slow;
        let start = std::time::Instant::now();
        let marker = f.tmp.path().join(format!("running-{pos}"));
        let child = cli(&f)
            .args(args)
            .env("WXKIT_VOICE_CMD_TIMEOUT_SECS", "1")
            .env("MARKER", &marker)
            .stderr(Stdio::piped())
            .spawn()?;
        while !marker.exists() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(marker.exists());
        let file = fs::File::open(&lock)?;
        file.try_lock()?;
        drop(file);
        let result = child.wait_with_output()?;
        let pid = fs::read_to_string(marker)?;
        assert!(!Command::new("kill")
            .args(["-0", pid.trim()])
            .output()?
            .status
            .success());
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("超时"));
        assert!(start.elapsed() < Duration::from_secs(10));
    }
    f.assert_readonly()
}

#[test]
fn voice_missing_key_and_schema_errors() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("message/media_0.db", true, |db| {
        db.execute_batch("CREATE TABLE broken(dummy)")?;
        Ok(())
    })?;
    let args = [
        "voice",
        "export",
        "--chat",
        ROOM,
        "--out",
        f.tmp.path().to_str().unwrap(),
    ];
    let missing = f.run(&args)?;
    assert!(String::from_utf8_lossy(&missing.stderr).contains("密钥"));
    f.import()?;
    let sql = f.run(&args)?;
    let reason = String::from_utf8_lossy(&sql.stderr);
    assert!(!sql.status.success() && reason.contains("SQL") && !reason.contains("密钥"));
    f.assert_readonly()
}

#[test]
fn voice_partial_shards_and_duplicates() -> Result<()> {
    let mut f = Fixture::new()?;
    for n in 0..3 {
        f.db(&format!("message/media_{n}.db"), n != 1, |db| {
            db.execute_batch(
                "CREATE TABLE Name2Id(user_name);INSERT INTO Name2Id VALUES('demo@chatroom');
            CREATE TABLE VoiceInfo(chat_name_id,create_time,local_id,svr_id,voice_data);
            INSERT INTO VoiceInfo VALUES(1,100,4,444,X'1234');",
            )?;
            Ok(())
        })?;
    }
    let dir = f.tmp.path().join("voices");
    let mut args = vec![
        "voice",
        "export",
        "--chat",
        ROOM,
        "--out",
        dir.to_str().unwrap(),
        "--server-id",
        "444",
    ];
    assert!(!f.run(&args)?.status.success());
    args.extend(["--limit", "0"]);
    assert_eq!(f.json(&args)?, serde_json::json!([]));
    args.truncate(8);
    f.import()?;
    let rows = f.json(&args)?;
    assert_eq!(rows["voices"].as_array().unwrap().len(), 1);
    assert_eq!(
        rows["skipped_databases"],
        serde_json::json!(["message/media_1.db"])
    );
    args[7] = "445";
    let missing = f.run(&args)?;
    assert!(String::from_utf8_lossy(&missing.stderr).contains("media_1.db"));
    args.truncate(6);
    args.push("--overwrite");
    assert_eq!(f.json(&args)?["items"].as_array().unwrap().len(), 1);
    f.assert_readonly()
}

struct Service(Child);
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(target_os = "macos")]
#[test]
fn http_default_root_uses_native_layout() -> Result<()> {
    let mut f = Fixture::new()?;
    f.root = f
        .user
        .join("Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files");
    f.db("session/session.db",true,|db|{
        db.execute_batch("CREATE TABLE SessionTable(username,unread_count,is_hidden,summary,last_timestamp,sort_timestamp);")?;
        Ok(())
    })?;
    f.import()?;
    let mut server = Service(
        Command::new(env!("CARGO_BIN_EXE_wxkit"))
            .env("HOME", &f.user)
            .env_remove("WXKIT_HTTP_TOKEN")
            .args(["serve", "--bind", "127.0.0.1:0"])
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let mut line = String::new();
    let mut logs = BufReader::new(server.0.stderr.take().unwrap());
    logs.read_line(&mut line)?;
    let addr = line
        .trim()
        .strip_prefix("wxkit http://")
        .context(line.clone())?;
    let mut s = TcpStream::connect(addr)?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    write!(
        s,
        "GET /api/v1/unread?messages_per_chat=0 HTTP/1.1\r\nHost: localhost\r\n\r\n"
    )?;
    let mut response = String::new();
    s.read_to_string(&mut response)?;
    let data: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1)?;
    assert_eq!(data["notification_layout"], "macos", "{data}");
    f.assert_readonly()
}

#[test]
fn http_routes_guard_and_live_sse() -> Result<()> {
    let mut f = Fixture::new()?;
    let db = database(&f)?;
    f.db("contact/contact.db", true, contacts)?;
    f.db("session/session.db",true,|db|{
        db.execute_batch("CREATE TABLE SessionTable(username,type,unread_count,is_hidden,summary,draft,status,last_timestamp,sort_timestamp,last_msg_locald_id,last_msg_type,last_msg_sub_type,last_msg_sender,last_sender_display_name,last_msg_ext_type);
        CREATE TABLE SessionNoContactInfoTable(username,session_title);
        INSERT INTO SessionTable(username,is_hidden,last_timestamp,sort_timestamp,unread_count) VALUES('wxid_friend',0,93,91,1);")?;
        Ok(())
    })?;
    f.db("sns/sns.db",true,|db|{
        db.execute_batch("CREATE TABLE SnsTimeLine(tid INTEGER,user_name TEXT,content TEXT,pack_info_buf TEXT);
        INSERT INTO SnsTimeLine VALUES(4,'guest','<TimelineObject><createTime>50000</createTime><contentDesc>timeline</contentDesc></TimelineObject>',X'80');")?;
        Ok(())
    })?;
    f.import()?;
    let refused = cli(&f)
        .args(["serve", "--bind", "0.0.0.0:0", "--allow-remote"])
        .output()?;
    assert!(
        !refused.status.success() && String::from_utf8_lossy(&refused.stderr).contains("--token")
    );
    let local = cli(&f)
        .args(["serve", "--allow-remote", "--bind", "127.0.0.1:0"])
        .output()?;
    assert!(!local.status.success() && String::from_utf8_lossy(&local.stderr).contains("--token"));
    let cors = cli(&f)
        .args(["serve", "--allow-cors", "--bind", "127.0.0.1:0"])
        .output()?;
    assert!(!cors.status.success() && String::from_utf8_lossy(&cors.stderr).contains("--token"));
    let mut server = Service(
        cli(&f)
            .args([
                "serve",
                "--bind",
                "127.0.0.1:0",
                "--token",
                "hello",
                "--allow-cors",
                "--cors-origin",
                "https://viewer.example",
            ])
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let mut line = String::new();
    let mut logs = BufReader::new(server.0.stderr.take().unwrap());
    logs.read_line(&mut line)?;
    let addr = line
        .trim()
        .strip_prefix("wxkit http://")
        .context(line.clone())?;
    let request = |method: &str, path: &str, auth: bool| -> Result<BufReader<TcpStream>> {
        let mut stream = TcpStream::connect(addr)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{}\r\n",
            if auth {
                "Authorization: Bearer hello\r\n"
            } else {
                ""
            }
        )?;
        Ok(BufReader::new(stream))
    };
    let query = |method: &str, path: &str, auth: bool, code: u16| -> Result<Value> {
        let mut response = String::new();
        request(method, path, auth)?.read_to_string(&mut response)?;
        assert!(
            response.starts_with(&format!("HTTP/1.1 {code}")),
            "{path} {response}"
        );
        assert!(response.contains("Access-Control-Allow-Origin: https://viewer.example"));
        Ok(serde_json::from_str(
            response.split_once("\r\n\r\n").unwrap().1,
        )?)
    };
    for host in [
        "example.com",
        "localhost.evil",
        "127.0.0.1:10\\evil",
        "localhost\r\nHost: localhost",
    ] {
        let mut s = TcpStream::connect(addr)?;
        write!(
            s,
            "GET /health HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer hello\r\n\r\n"
        )?;
        let mut reply = String::new();
        s.read_to_string(&mut reply)?;
        assert!(reply.starts_with("HTTP/1.1 400"));
    }
    query("GET", "/health", false, 401)?;
    query("GET", "/health?token=hello", false, 401)?;
    query("POST", "/health", true, 405)?;
    query("GET", "/api/v1/clean/run", true, 404)?;
    query("GET", "/api/v1/clean/plan?execute=true", true, 400)?;
    query("GET", "/api/v1/messages?chat=%GG", true, 400)?;
    query("GET", "/api/v1/messages?limit=no", true, 400)?;
    for (route, status) in [
        ("stats?tz=invalid", 400),
        ("contacts/detail?query=absent-test", 404),
        ("messages?chat=absent-test", 404),
    ] {
        let body = query("GET", &format!("/api/v1/{route}"), true, status)?;
        for key in ["code", "message", "hint"] {
            assert!(body["error"][key].is_string())
        }
    }
    assert_eq!(query("GET", "/health", true, 200)?["ok"], true);
    assert_eq!(
        query("GET", "/api/v1/unread", true, 200)?["notification_layout"],
        "unknown"
    );
    assert_eq!(
        query("GET", "/api/v1", true, 200)?["routes"]
            .as_array()
            .unwrap()
            .len(),
        28
    );
    for path in [
        "messages?chat=demo&chat=other",
        "contacts?kind=all&kind=person",
        "sns/notifications?kind=like&kind=comment",
        "report?chat=a&chat=b",
        "messages/search?keyword=abc&cursor=invalid",
        "clean/plan?min_size=bad",
        "clean/plan?chat_kind=invalid",
        "events?interval_ms=500&interval_ms=200",
        "messages?chat=demo%40chatroom&offset=10001",
        "messages/revoked?raw=true",
        "report?year=2026&since=1",
        "report?out=file",
        "relations/bonds?as_of=no",
        "index/status?clear=true",
    ] {
        query("GET", &format!("/api/v1/{path}"), true, 400)?;
    }
    for path in [
        "report?year=2026&tz=+08:00",
        "report?year=2026&tz=%2B08:00",
        "extras/money",
        "extras/files",
        "extras/mini",
        "relations/awaiting?include_groups=true&include_muted=1",
        "sns/notifications?raw=true",
        "relations/bonds?sort=active&recent_days=7&min_messages=2",
        "index/status",
        "sessions",
        "accounts",
        "unread",
        "new-messages",
        "contacts",
        "contacts/search?query=Alice",
        "contacts/detail?query=wxid_friend",
        "messages/search?keyword=Needle",
        "messages/context?chat=demo%40chatroom&server_id=101",
        "messages/revoked",
        "sns",
        "sns/search?keyword=timeline",
        "stats",
        "storage/summary",
        "storage/chats",
        "clean/plan?allow_recent=1&allow_unverified_thumbs=true&chat_kind=wxid_friend%3Dthumb&chat_kind=wxid_friend%3Dvideo",
        "messages/search?chat=demo%40chatroom&chat=wxid_friend&type=text&type=image",
        "clean/plan",
    ] {
        query("GET", &format!("/api/v1/{path}"), true, 200)?;
    }
    assert_eq!(
        query("GET", "/api/v1/messages?chat=demo%40chatroom", true, 200)?["messages"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        query("GET", "/api/v1/clean/plan?details=true", true, 200)?["details_truncated"],
        false
    );
    let mut stream=request("GET","/api/v1/events?token=hello&chat=demo%40chatroom&interval_ms=200&max_events=1&timeout_secs=5",false)?;
    let mut header = String::new();
    while !header.ends_with("\r\n\r\n") && stream.read_line(&mut header)? > 0 {}
    assert!(header.contains("text/event-stream"), "{header}");
    add(&db, 601, "live-event")?;
    let mut data = String::new();
    stream.read_to_string(&mut data)?;
    assert!(
        data.contains("event: message\ndata: ") && data.contains("live-event"),
        "{data}"
    );
    let catalog = query("GET", "/api/v1", true, 200)?;
    let routes = catalog["routes"].as_array().unwrap();
    for (path, repeatable) in [
        ("/api/v1/messages", vec!["type"]),
        (
            "/api/v1/clean/plan",
            vec!["kind", "chat", "chat_kind", "protect", "ext"],
        ),
    ] {
        let route = routes.iter().find(|r| r["path"] == path).unwrap();
        assert_eq!(route["repeatable"], serde_json::json!(repeatable));
    }
    let mut errors = request("GET", "/api/v1/events?interval_ms=200&timeout_secs=4", true)?;
    let mut ready = String::new();
    while !ready.ends_with(": ready\n\n") && errors.read_line(&mut ready)? > 0 {}
    let broken = f.root.join(ACCOUNT).join("db_storage/message/message_9.db");
    fs::write(&broken, [1u8; 4096])?;
    let mut event = String::new();
    errors.read_to_string(&mut event)?;
    assert!(event.starts_with("event: error\ndata: {") && event.ends_with("\n\n"));
    fs::remove_file(broken)?;
    let mut streams = vec![];
    for _ in 0..8 {
        let mut s = request("GET", "/api/v1/events?timeout_secs=10", true)?;
        let mut line = String::new();
        s.read_line(&mut line)?;
        assert!(line.contains("200"));
        streams.push(s);
    }
    query("GET", "/api/v1/events", true, 503)?;
    query("GET", "/health", true, 200)?;
    f.assert_readonly()
}
