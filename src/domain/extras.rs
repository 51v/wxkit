use super::{
    message::{self, element, tag_text, Kind, Message},
    report::local_time,
    Databases,
};
use crate::cli::{contact_book_or_empty, resolve_chat_username};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::{cmp::Reverse, collections::BTreeMap};

#[derive(clap::Subcommand)]
pub enum Command {
    /// 汇总转账与红包，未知金额单列
    Money(Filter),
    /// 汇总文件类型、大小与聊天记录卡片
    Files(Filter),
    /// 统计小程序分享
    Mini(Filter),
}

#[derive(clap::Args)]
pub struct Filter {
    /// 限定会话，可重复指定
    #[arg(long)]
    chat: Vec<String>,
    /// 起始时间（含），支持日期、时间或 Unix 秒
    #[arg(long, allow_negative_numbers = true)]
    since: Option<String>,
    /// 截止时间（含），仅填日期时包含当天
    #[arg(long, allow_negative_numbers = true)]
    until: Option<String>,
    /// 日期和时间的固定时区偏移，如 +08:00
    #[arg(long, allow_hyphen_values = true)]
    tz: Option<String>,
    /// 各项排行最多显示的条数
    #[arg(long, default_value_t = 20)]
    top: usize,
    /// 最多返回的明细条数
    #[arg(long, default_value_t = 50)]
    limit: usize,
}

fn fen(s: &str) -> Option<i64> {
    let s = s
        .trim()
        .trim_start_matches(['¥', '￥'])
        .trim_end_matches('元')
        .trim();
    let (units, frac) = s.split_once('.').unwrap_or((s, ""));
    let digits;
    let units = if units.contains(',') {
        let mut parts = units.split(',');
        if !(1..=3).contains(&parts.next()?.len()) || !parts.all(|p| p.len() == 3) {
            return None;
        }
        digits = units.replace(',', "");
        &digits
    } else {
        units
    };
    if !units
        .bytes()
        .chain(frac.bytes())
        .all(|c| c.is_ascii_digit())
        || frac.len() > 2
    {
        return None;
    }
    let cents = match frac.len() {
        0 => 0,
        1 => frac.parse::<i64>().ok()? * 10,
        _ => frac.parse().ok()?,
    };
    units
        .parse::<i64>()
        .ok()?
        .checked_mul(100)?
        .checked_add(cents)
}

fn field(xml: &str, key: &str) -> Option<String> {
    tag_text(xml, key)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn detail(m: Message) -> Value {
    let mut row = json!({"chat_username":m.chat_username,"chat_name":m.chat_name,"create_time":m.create_time,
        "sender_username":m.sender_username,"sender_name":m.sender_name,"is_self":m.is_self,"sender_role":m.sender_role,
        "server_id":m.server_id,"msg_type":m.msg_type});
    let raw = m.raw.as_deref().unwrap_or_default();
    let app = element(raw, "appmsg").unwrap_or(raw);
    let title = field(app, "title");
    match m.msg_type {
        "transfer" | "red_packet" => {
            let pay = element(app, "wcpayinfo").unwrap_or(app);
            for k in [
                "feedesc",
                "pay_memo",
                "transferid",
                "sendertitle",
                "receivertitle",
            ] {
                row[k] = json!(field(pay, k));
            }
            row["amount_fen"] = json!(row["feedesc"].as_str().and_then(fen));
            if m.msg_type == "transfer" {
                let sub = field(pay, "paysubtype").and_then(|v| v.parse::<i64>().ok());
                row["paysubtype"] = json!(sub);
                row["event"] = json!(match sub {
                    Some(1) => "initiated".to_owned(),
                    Some(3) => "received".to_owned(),
                    Some(4) => "returned".to_owned(),
                    Some(n) => format!("subtype_{n}"),
                    None => "unknown".to_owned(),
                });
            }
        }
        "file" => {
            let attach = element(app, "appattach").unwrap_or(app);
            let ext = field(attach, "fileext")
                .map(|s| s.trim_start_matches('.').to_lowercase())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    title
                        .as_ref()?
                        .rsplit_once('.')
                        .map(|(_, s)| s.trim().to_lowercase())
                        .filter(|s| !s.is_empty())
                });
            row["fileext"] = json!(ext);
            row["total_bytes"] =
                json!(field(attach, "totallen").and_then(|v| v.parse::<u64>().ok()));
            row["title"] = json!(title);
        }
        "miniprogram" => {
            let username = element(app, "weappinfo").and_then(|s| field(s, "username"));
            let name = field(app, "sourcedisplayname")
                .or_else(|| element(raw, "appinfo").and_then(|s| field(s, "appname")));
            row["app_username"] = json!(username);
            row["app_name"] = json!(name);
            row["title"] = json!(title);
        }
        _ => (),
    }
    row
}

#[derive(Default, Serialize)]
struct Totals {
    count: usize,
    sent: usize,
    received: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    known_total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unknown_size_count: Option<usize>,
    unknown_sender: usize,
    #[serde(flatten)]
    money: Option<Money>,
}

#[derive(Default, Serialize)]
struct Money {
    transfer_count: usize,
    direction_unknown_count: usize,
    red_packet_count: usize,
    red_packet_amount_unknown_count: usize,
    red_packet_sent: usize,
    red_packet_received: usize,
    amount_known_count: usize,
    amount_unknown_count: usize,
    initiated_amount_fen: i64,
    received_amount_fen: i64,
    refunded_amount_fen: i64,
    unknown_status_amount_fen: i64,
    unmerged_event_count: usize,
    unknown_direction_count: usize,
}

impl Totals {
    fn add(&mut self, row: &Value) -> Result<()> {
        let sent = row["is_self"] == true;
        self.count += 1;
        if row["sender_role"] == "unknown" {
            self.unknown_sender += 1;
        }
        if row["direction"] != "unknown" && row["sender_role"] != "unknown" {
            self.sent += usize::from(sent);
            self.received += usize::from(!sent);
        }
        if row["msg_type"] == "file" {
            let bytes = self.known_total_bytes.get_or_insert(0);
            let missing = self.unknown_size_count.get_or_insert(0);
            if let Some(size) = row["total_bytes"].as_u64() {
                *bytes = bytes.checked_add(size).context("文件大小合计溢出")?;
            } else {
                *missing += 1;
            }
        } else if matches!(row["msg_type"].as_str(), Some("transfer" | "red_packet")) {
            let m = self.money.get_or_insert_with(Money::default);
            if row["msg_type"] == "transfer" {
                m.transfer_count += 1;
                m.unmerged_event_count += usize::from(row["transferid"].is_null());
                m.direction_unknown_count += usize::from(row["direction"] == "unknown");
            } else {
                m.red_packet_count += 1;
                m.red_packet_amount_unknown_count += usize::from(row["amount_fen"].is_null());
                m.red_packet_sent += usize::from(sent);
                m.red_packet_received += usize::from(row["sender_role"] == "other");
                m.unknown_direction_count += usize::from(row["sender_role"] == "unknown");
                return Ok(());
            }
            if let Some(n) = row["amount_fen"].as_i64() {
                let amount = match row["status"].as_str() {
                    Some("initiated") => &mut m.initiated_amount_fen,
                    Some("received") => &mut m.received_amount_fen,
                    Some("refunded") => &mut m.refunded_amount_fen,
                    _ => &mut m.unknown_status_amount_fen,
                };
                *amount = amount.checked_add(n).context("金额合计溢出")?;
                m.amount_known_count += 1;
            } else {
                m.amount_unknown_count += 1;
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Event {
    server_id: i64,
    create_time: i64,
    paysubtype: Option<i64>,
    event: String,
    is_self: bool,
    sender_role: String,
}

#[derive(Default)]
struct Transfer {
    first: Value,
    events: Vec<Event>,
}

impl Transfer {
    fn merge(&mut self, mut row: Value) {
        if self.first.is_null() {
            self.first = row;
            return;
        }
        let rank = |r: &Value| {
            (
                r["paysubtype"] != 1,
                r["create_time"].as_i64(),
                r["server_id"].as_i64(),
            )
        };
        if rank(&row) < rank(&self.first) {
            std::mem::swap(&mut self.first, &mut row);
        }
        for k in ["amount_fen", "feedesc", "pay_memo"] {
            if self.first[k].is_null() {
                self.first[k] = row[k].take();
            }
        }
    }
    fn add(&mut self, row: Value) {
        self.events.push(Event {
            server_id: row["server_id"].as_i64().unwrap(),
            create_time: row["create_time"].as_i64().unwrap(),
            paysubtype: row["paysubtype"].as_i64(),
            event: row["event"].as_str().unwrap().to_owned(),
            is_self: row["is_self"] == true,
            sender_role: row["sender_role"].as_str().unwrap_or("unknown").into(),
        });
        self.merge(row);
    }
    fn finish(mut self) -> Value {
        self.events.sort_by_key(|e| (e.create_time, e.server_id));
        self.first["events"] = json!(self.events);
        self.first["status"] = json!(match self.events.last().and_then(|e| e.paysubtype) {
            Some(1) => "initiated",
            Some(3) => "received",
            Some(4) => "refunded",
            _ => "unknown",
        });
        self.first["direction"] = json!(if self.first["paysubtype"] != 1
            || self.first["sender_role"] == "unknown"
        {
            "unknown"
        } else if self.first["is_self"] == true {
            "sent"
        } else {
            "received"
        });
        self.first
    }
}

// 每个分片只保留聚合计数、待归并的转账和两组有界明细。
#[derive(Default)]
struct Part {
    events: usize,
    cards: usize,
    unknown: usize,
    decode_errors: usize,
    transfers: BTreeMap<String, Transfer>,
    total: Totals,
    counts: BTreeMap<(&'static str, String), Totals>,
    details: BTreeMap<(i64, usize), Value>,
    largest: BTreeMap<(Option<u64>, usize), Value>,
    error: Option<anyhow::Error>,
}

fn retain_top<K: Ord>(map: &mut BTreeMap<K, Value>, key: K, row: Value, n: usize) {
    if n > 0 {
        map.insert(key, row);
        if map.len() > n {
            map.pop_first();
        }
    }
}

impl Part {
    fn count(
        &mut self,
        mut row: Value,
        o: &Filter,
        groups: &[(&str, &'static str)],
        offset: time::UtcOffset,
    ) -> Result<()> {
        if matches!(row["msg_type"].as_str(), Some("transfer" | "red_packet")) {
            let t = local_time(row["create_time"].as_i64().unwrap(), offset)?;
            row["month"] = json!(format!("{:04}-{:02}", t.year(), t.month() as u8));
        }
        self.total.add(&row)?;
        for &(_, key) in groups.iter().chain(&[("by_chat", "chat_username")]) {
            let id = row[key].as_str().unwrap_or("unknown");
            self.counts
                .entry((key, id.to_owned()))
                .or_default()
                .add(&row)?;
        }
        if row["msg_type"] == "file" {
            retain_top(
                &mut self.largest,
                (row["total_bytes"].as_u64(), self.events),
                row.clone(),
                o.top,
            );
        }
        retain_top(
            &mut self.details,
            (row["create_time"].as_i64().unwrap(), self.events),
            row,
            o.limit,
        );
        Ok(())
    }
}

impl Totals {
    fn merge(&mut self, other: Self) -> Result<()> {
        self.count += other.count;
        self.sent += other.sent;
        self.received += other.received;
        self.unknown_sender += other.unknown_sender;
        if let Some(n) = other.unknown_size_count {
            *self.unknown_size_count.get_or_insert(0) += n;
        }
        if let Some(bytes) = other.known_total_bytes {
            self.known_total_bytes = Some(
                self.known_total_bytes
                    .unwrap_or_default()
                    .checked_add(bytes)
                    .context("文件大小合计溢出")?,
            );
        }
        if let Some(x) = other.money {
            let m = self.money.get_or_insert_with(Money::default);
            m.transfer_count += x.transfer_count;
            m.direction_unknown_count += x.direction_unknown_count;
            m.red_packet_count += x.red_packet_count;
            m.red_packet_amount_unknown_count += x.red_packet_amount_unknown_count;
            m.red_packet_sent += x.red_packet_sent;
            m.red_packet_received += x.red_packet_received;
            m.amount_known_count += x.amount_known_count;
            m.amount_unknown_count += x.amount_unknown_count;
            m.unmerged_event_count += x.unmerged_event_count;
            m.unknown_direction_count += x.unknown_direction_count;
            for (sum, n) in [
                (&mut m.initiated_amount_fen, x.initiated_amount_fen),
                (&mut m.received_amount_fen, x.received_amount_fen),
                (&mut m.refunded_amount_fen, x.refunded_amount_fen),
                (
                    &mut m.unknown_status_amount_fen,
                    x.unknown_status_amount_fen,
                ),
            ] {
                *sum = sum.checked_add(n).context("金额合计溢出")?;
            }
        }
        Ok(())
    }
}

pub fn run(dbs: &Databases<'_>, cmd: &Command) -> Result<Value> {
    let (o, kinds, groups): (&Filter, &[Kind], &[(&str, &'static str)]) = match cmd {
        Command::Money(o) => (
            o,
            &[Kind::Transfer, Kind::RedPacket],
            &[("by_month", "month")],
        ),
        Command::Files(o) => (
            o,
            &[Kind::File, Kind::ChatHistory],
            &[("by_sender", "sender_username"), ("by_ext", "fileext")],
        ),
        Command::Mini(o) => (
            o,
            &[Kind::Miniprogram],
            &[("by_sender", "sender_username"), ("by_app", "app_name")],
        ),
    };
    let range =
        message::time_range_in_offset(o.since.as_deref(), o.until.as_deref(), o.tz.as_deref())?;
    let offset = message::parse_offset(o.tz.as_deref())?;
    let book = contact_book_or_empty(dbs);
    let chats = o
        .chat
        .iter()
        .map(|s| resolve_chat_username(dbs, &book, s))
        .collect::<Result<Vec<_>>>()?;
    let (parts, skipped) =
        message::analyze(dbs, &book, &chats, range, kinds, |p: &mut Part, m| {
            p.events += 1;
            p.decode_errors += usize::from(m.decode_error);
            if m.msg_type == "chat_history" {
                p.cards += 1;
                return;
            }
            let mut row = detail(m);
            if row["msg_type"] == "miniprogram" && row["app_name"].is_null() {
                p.unknown += 1;
                row["app_name"] = json!("unknown");
            }
            if row["msg_type"] == "transfer" {
                if let Some(id) = row["transferid"].as_str() {
                    p.transfers.entry(id.to_owned()).or_default().add(row);
                    return;
                }
                let mut transfer = Transfer::default();
                transfer.add(row);
                row = transfer.finish();
            }
            if let Err(e) = p.count(row, o, groups, offset) {
                p.error = Some(e);
            }
        })?;
    let mut all = Part::default();
    for part in parts {
        if let Some(e) = part.error {
            return Err(e);
        }
        all.total.merge(part.total)?;
        for (key, t) in part.counts {
            all.counts.entry(key).or_default().merge(t)?;
        }
        for (id, t) in part.transfers {
            let transfer = all.transfers.entry(id).or_default();
            transfer.merge(t.first);
            transfer.events.extend(t.events);
        }
        for ((time, i), row) in part.details {
            retain_top(&mut all.details, (time, all.events + i), row, o.limit);
        }
        for ((size, i), row) in part.largest {
            retain_top(&mut all.largest, (size, all.events + i), row, o.top);
        }
        all.events += part.events;
        all.decode_errors += part.decode_errors;
        all.cards += part.cards;
        all.unknown += part.unknown;
    }
    let events = all.events;
    for transfer in std::mem::take(&mut all.transfers).into_values() {
        all.events += 1;
        all.count(transfer.finish(), o, groups, offset)?;
    }
    let mut total = all.total;
    let mut result = json!({"since":range.0,"until":range.1,"tz":message::timezone(o.tz.as_deref())?,"decode_error_count":all.decode_errors,"skipped_shards":skipped.skipped_shards,"shard_errors":skipped.shard_errors,"details":all.details.into_values().rev().collect::<Vec<_>>()});
    match cmd {
        Command::Money(_) => {
            let money = total.money.get_or_insert_with(Money::default);
            result["red_packet_amount_unknown_ratio"] = json!(
                money.red_packet_amount_unknown_count as f64 / money.red_packet_count.max(1) as f64
            );
            result["event_count"] = json!(events);
            result["accounting_note"]=json!("转账按 transferid 归并，以窗口内最后事件状态分列已知金额（分）。无 ID 事件逐条列入对应状态，可能重复。红包另计，不能据此计算净收支。");
        }
        Command::Files(_) => {
            total.known_total_bytes.get_or_insert(0);
            total.unknown_size_count.get_or_insert(0);
            result["chat_history_cards"] = json!(all.cards);
            result["largest_files"] = json!(all.largest.into_values().rev().collect::<Vec<_>>());
        }
        Command::Mini(_) => {
            result["unknown_count"] = json!(all.unknown);
            result["recognized_count"] = json!(events - all.unknown);
        }
    }
    result
        .as_object_mut()
        .unwrap()
        .extend(serde_json::to_value(total)?.as_object().unwrap().clone());
    for &(name, key) in groups.iter().chain(&[("by_chat", "chat_username")]) {
        let mut items = BTreeMap::new();
        for ((field, id), t) in &all.counts {
            if *field != key {
                continue;
            }
            let mut v = json!(t);
            v[key] = json!(id);
            if let Some((prefix, _)) = key.split_once("_username") {
                v[format!("{prefix}_name")] = json!(book.name(id));
            }
            let month = key == "month";
            retain_top(
                &mut items,
                (if month { 0 } else { t.count }, Reverse(id)),
                v,
                if month { usize::MAX } else { o.top },
            );
        }
        result[name] = json!(items.into_values().rev().collect::<Vec<_>>());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn amounts_are_exact_or_unknown() {
        assert_eq!(fen("￥0.29"), Some(29));
        assert_eq!(fen("¥1,234.56"), Some(123456));
        assert_eq!(fen("1,2.99"), None);
        assert_eq!(fen(" 12.3 元"), Some(1230));
        for bad in ["红包", "1.999", "-1", "9999999999999999999", "1e2"] {
            assert_eq!(fen(bad), None);
        }
    }
}
