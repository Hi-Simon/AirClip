// SPDX-License-Identifier: GPL-2.0-only
//! 入口适配。插件使用原版 JSON Lines，桌面入口只注册本进程函数，永不从标准输入获取许可。
use crate::gate::{self, Command, Network};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
/// 仅可信的桌面入口在 gate 初始化之前设置一次。默认只承认 NPP 的读写许可。
pub(crate) struct LocalHost {
    pub status: fn(&str, &'static str, &'static str),
    pub permitted: fn() -> bool,
    pub start_files: fn() -> bool,
    pub stop_files: fn(),
}
static LOCAL: std::sync::OnceLock<LocalHost> = std::sync::OnceLock::new();
pub(crate) fn local() -> Option<&'static LocalHost> {
    LOCAL.get()
}
pub(crate) fn install(h: LocalHost) -> bool {
    gate::ADMIT.set(h.permitted).is_ok() && LOCAL.set(h).is_ok()
}
pub(crate) fn authorized() -> bool {
    gate::current()
}
static NEXT: AtomicU64 = AtomicU64::new(1);
static CALL: Mutex<Option<(u64, SyncSender<Response>)>> = Mutex::new(None);
type Bar = (String, &'static str, &'static str);
static LAST: Mutex<Option<Bar>> = Mutex::new(None);
const MAX_LINE: u64 = 410_000;
enum Response {
    Text(Zeroizing<String>),
    WritePermitted,
    Revoked,
    Skip,
    Busy,
}
pub enum Access {
    Text(Zeroizing<String>),
    Refused,
    Skip,
}
fn seq() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}
fn emit(object: Value) -> bool {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &object).is_ok()
        && out.write_all(b"\n").is_ok()
        && out.flush().is_ok()
}
// 仅在不支持备忘录表示时临时保存一个经筛选的系统格式名，不保留正文。
// 只有本机用户点击专属按钮才将名称送到状态栏。下一条状态和会话撤销使其失效。
static DETAIL: Mutex<Option<(Instant, String)>> = Mutex::new(None);
pub fn explain_skip(s: &crate::rich::Skipped) {
    let Some(name) = s.system_type.as_ref().filter(|_| local().is_none()) else {
        return item_status(s.reason, "neutral", "pause");
    };
    if !gate::current() {
        return;
    }
    let mut last = LAST.lock().unwrap();
    let msg = json!({"call":"set_bar","seq":seq(),"visible":true,
        "text":format!("NekoClip · {}",s.reason),"tone":"neutral",
        "actions":[{"id":"pause","label":"暂停"},{"id":"note_format","label":"查看格式"}]});
    if emit(msg) {
        *last = Some((s.reason.to_owned(), "neutral", "note_format"));
        *DETAIL.lock().unwrap() = Some((Instant::now(), name.clone()));
    }
}
#[cfg(test)]
pub(crate) fn test_note_status(desktop: bool) -> bool {
    let last = LAST.lock().unwrap();
    let action = if desktop { "pause" } else { "note_format" };
    *last
        == Some((
            "备忘录附有未支持的格式 · 未读取文字".to_owned(),
            if desktop { "item" } else { "neutral" },
            action,
        ))
        && DETAIL.lock().unwrap().is_none() == desktop
}
fn show_format() {
    if local().is_some() || !gate::current() {
        return;
    }
    let mut last = LAST.lock().unwrap();
    if !matches!(*last, Some((_, _, "note_format"))) {
        return;
    }
    let Some((at, name)) = DETAIL.lock().unwrap().take() else {
        return;
    };
    let label = if at.elapsed() < Duration::from_secs(120) {
        format!("NekoClip · 已跳过 {name}")
    } else {
        "NekoClip · 格式信息已过期，请重新复制".to_owned()
    };
    let msg = json!({"call":"set_bar","seq":seq(),"visible":true,"tone":"neutral",
        "text":label,"actions":[{"id":"pause","label":"暂停"}]});
    *last = None;
    emit(msg);
}
/// 单项粘贴结果与传输会话分开。保留插件既有提示类型。
pub(crate) fn item_status(text: &str, tone: &'static str, action: &'static str) {
    let level = if local().is_some() && tone != "ok" {
        "item"
    } else {
        tone
    };
    status(text, level, action);
}
pub(crate) fn item_ok() {
    if local().is_none() {
        return;
    }
    // connected 也要写 LAST，先释放锁。只在需清理上一个条目提醒时刷新面板。
    let refresh = LAST
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|(_, tone, _)| *tone == "item");
    if refresh {
        connected();
    }
}
pub(crate) fn phone_locked() {
    let tone = if local().is_some() {
        "locked"
    } else {
        "neutral"
    };
    status("等待 iPhone 解锁或重新连接", tone, "pause");
}
pub fn status(text: &str, tone: &'static str, action: &'static str) {
    if gate::plan().exit {
        return;
    }
    let mut last = LAST.lock().unwrap();
    *DETAIL.lock().unwrap() = None;
    if last
        .as_ref()
        .is_some_and(|(old, t, a)| old == text && *t == tone && *a == action)
    {
        return;
    }
    let new = (text.to_owned(), tone, action);
    if let Some(host) = local() {
        *last = Some(new);
        drop(last);
        (host.status)(text, tone, action);
        return;
    }
    let button = match action {
        "pause" => Some(("pause", "暂停")),
        "resume" => Some(("resume", "继续")),
        "cancel" => Some(("pause", "取消配对")),
        "retry" => Some(("retry", "重试")),
        _ => None,
    };
    let mut v = json!({"call":"set_bar","seq":seq(),"visible":!text.is_empty()});
    if !text.is_empty() {
        v["text"] = Value::String(format!("NekoClip · {text}"));
        v["tone"] = Value::String(tone.to_string());
        if let Some((id, label)) = button {
            v["actions"] = json!([{"id":id,"label":label}])
        }
    }
    if emit(v) {
        *last = Some(new)
    }
}
// 只保留从本人已授权连接中读出的数字版本，供两个入口显示。设备标识和签名不进入状态栏。
static RELEASE: Mutex<Option<String>> = Mutex::new(None);
pub(crate) fn identified(version: String) {
    *RELEASE.lock().unwrap() = Some(version);
}
pub(crate) fn connected() {
    let version = RELEASE.lock().unwrap().clone();
    if let Some(version) = version {
        status(&format!("已连接 iOS {version} · 双向同步中"), "ok", "pause")
    } else {
        status("已连接 iPhone · 双向同步中", "ok", "pause")
    }
}
pub fn pair_waiting() {
    status(
        if local().is_some() {
            "在 iPhone 的「设置 → 开发者 → 配对的电脑」选择 NekoClip Desktop (Windows)"
        } else {
            "在 iPhone 设置 → 开发者 → 配对的电脑，选择 NekoClip (Windows)"
        },
        "neutral",
        "cancel",
    );
}
pub(crate) fn invalidate_status() {
    let mut last = LAST.lock().unwrap();
    *last = None;
    *DETAIL.lock().unwrap() = None;
}
pub fn cancel_waiter() {
    drop(CALL.lock().unwrap().take())
}
fn command(v: &Value) -> Option<Command> {
    match v["do"].as_str()? {
        "config" if v["values"]["paired_content"] == true && v["values"]["sync_files"] == true => {
            Some(Command::EnableFiles)
        }
        "config" => Some(Command::Config(
            v["values"]["paired_content"].as_bool() == Some(true),
        )),
        "network" => Some(Command::Net(Network::parse(
            v["address"].as_str(),
            v["prefix"].as_u64(),
        ))),
        "radio_yield" => Some(Command::Radio(v["on"].as_bool().unwrap_or(true))),
        "ui_action" if v["source"] == "bar" => match v["id"].as_str()? {
            "pause" => Some(Command::Pause(true)),
            "resume" => Some(Command::Pause(false)),
            "retry" => Some(Command::Retry),
            _ => None,
        },
        "quit" => Some(Command::Exit),
        _ => None,
    }
}
// 只有原版已接受 clipboard 调用，才会返回这个固定的参数校验结果。
// 请求省略正文，不更改剪贴板，也不会产生正文通知。版本改变或拒绝时停止写入。
fn decode(v: &mut Value) -> Response {
    if v["ok"] == true {
        if let Value::String(t) = v["text"].take() {
            return Response::Text(Zeroizing::new(t));
        }
        return Response::Skip;
    }
    if v["ok"] != false {
        return Response::Revoked;
    }
    match v["error"].as_str() {
        Some("text is missing") => Response::WritePermitted,
        Some("too often" | "the clipboard is busy" | "host busy") => Response::Busy,
        Some("private") => Response::Skip,
        _ => Response::Revoked,
    }
}
pub(crate) fn receive(mut v: Value) {
    if v["do"] == "reply" {
        if let Some(seq) = v["seq"].as_u64() {
            let mut cell = CALL.lock().unwrap();
            if cell.as_ref().is_some_and(|(pending, _)| *pending == seq)
                && let Some((_, tx)) = cell.take()
            {
                let _ = tx.try_send(decode(&mut v));
            }
        }
        if let Some(Value::String(s)) = v.get_mut("text") {
            zeroize::Zeroize::zeroize(s)
        }
    } else if v["do"] == "ui_action" && v["source"] == "bar" && v["id"] == "note_format" {
        show_format();
    } else if let Some(c) = command(&v) {
        gate::apply(c)
    }
}
pub fn input() {
    let mut reader = io::stdin().lock();
    // 预留最大长度，避免后台扩容时把部分剪贴板正文留在旧的内存块。
    let mut line = Zeroizing::new(Vec::with_capacity(MAX_LINE as usize));
    loop {
        line.clear();
        let Ok(n) = reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) else {
            break;
        };
        if n == 0 || line.last() != Some(&b'\n') {
            break;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line.as_slice()) else {
            break;
        };
        use zeroize::Zeroize;
        line.as_mut_slice().zeroize();
        if !v.is_object() {
            break;
        }
        receive(v);
        if gate::plan().exit {
            break;
        }
    }
}
fn call(name: &'static str) -> Response {
    if local().is_some() || !gate::current() {
        return Response::Revoked;
    }
    let id = seq();
    let (tx, rx) = sync_channel(1);
    {
        let mut slot = CALL.lock().unwrap();
        if slot.is_some() {
            return Response::Busy;
        }
        *slot = Some((id, tx));
    }
    let request = json!({"call":name,"seq":id});
    #[cfg(test)]
    let posted = {
        receive(crate::station::mock_broker(&request));
        true
    };
    #[cfg(not(test))]
    let posted = gate::current() && emit(request);
    let out = if posted {
        rx.recv_timeout(Duration::from_millis(1800))
            .unwrap_or(Response::Revoked)
    } else {
        Response::Revoked
    };
    cancel_waiter();
    if gate::current() {
        out
    } else {
        Response::Revoked
    }
}
pub fn write_allowed() -> bool {
    if local().is_some() {
        return authorized();
    }
    matches!(call("clipboard"), Response::WritePermitted)
}
pub fn read(last: &mut Option<Instant>, valid: impl Fn() -> bool) -> Access {
    for _ in 0..2 {
        // 宿主限制每秒一次。窗口内的后续复制会作废旧版本，只处理最新的一代。
        if let Some(at) = last {
            let plan = gate::plan();
            if !plan.eligible() {
                return Access::Refused;
            }
            let wait = Duration::from_millis(1010).saturating_sub(at.elapsed());
            if !wait.is_zero() {
                gate::wait(plan, Some(wait))
            }
        }
        if !gate::current() || !valid() {
            return Access::Skip;
        }
        *last = Some(Instant::now());
        match call("read_clipboard") {
            Response::Text(body) if valid() => return Access::Text(body),
            Response::Busy => continue,
            Response::Revoked => return Access::Refused,
            _ => return Access::Skip,
        }
    }
    Access::Skip
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_implicit_authority() {
        for values in [
            json!({}),
            json!({"paired_content":"true"}),
            json!({"paired_media":true,"receive_pdf":true}),
            json!({"enabled":true}),
            json!({"paired":true}),
            json!({"paired_content":1}),
        ] {
            assert!(matches!(
                command(&json!({"do":"config","values":values})),
                Some(Command::Config(false))
            ))
        }
        assert!(matches!(
            command(&json!({"do":"config","values":{"paired_content":true}})),
            Some(Command::Config(true))
        ));
        assert!(command(&json!({"do":"ui_action","source":"tray","id":"resume"})).is_none());
        assert!(command(&json!({"do":"ui_action","source":"bar","id":"enable"})).is_none());
        assert!(matches!(
            command(&json!({"do":"radio_yield"})),
            Some(Command::Radio(true))
        ));
    }
    #[test]
    fn pdf_requires_two_true_booleans() {
        let mut p = crate::gate::Plan::default();
        for (main, files, want) in [
            (json!(true), json!(true), true),
            (json!(true), json!(1), false),
            (json!(false), json!(true), false),
            (json!(true), json!(null), false),
        ] {
            let action = command(
                &json!({"do":"config","values":{"paired_content":main,"sync_files":files}}),
            )
            .unwrap();
            p.change(action);
            assert_eq!(p.files, want);
        }
    }
    #[test]
    fn fail_closed_except_exact_proof() {
        for mut v in [
            json!({"ok":false,"error":"permission: clipboard"}),
            json!({"ok":true,"error":"text is missing"}),
            json!({"error":"text is missing"}),
            json!({"ok":true}),
            json!({"ok":false,"error":"unknown call"}),
        ] {
            assert!(!matches!(decode(&mut v), Response::WritePermitted))
        }
        assert!(matches!(
            decode(&mut json!({"ok":false,"error":"text is missing"})),
            Response::WritePermitted
        ));
        let mut v = json!({"ok":true,"text":"  中文😀\r\n "});
        assert!(matches!(decode(&mut v),Response::Text(s) if *s=="  中文😀\r\n "));
        assert!(v["text"].is_null())
    }
}
