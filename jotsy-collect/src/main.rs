//! jotsy 随手收集 · 绿色桌面小工具（窗口界面）
//! Ctrl+Alt+J 抓剪贴板 → 本地 inbox → 每晚定时推成 jotsy 当天的一篇《今日收集》。
//! 数据全在 exe 同级的 jotsy-collect-data\ 里，整个文件夹拷走就能换电脑。

#![windows_subsystem = "windows"]

mod mcp;
mod store;

use eframe::egui;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};
use store::{Config, Item};

static IO_LOCK: Mutex<()> = Mutex::new(());
/// 最近一条提示（热键线程/定时线程/界面共用），配一个序号让界面知道有新的
static NOTICE: Mutex<String> = Mutex::new(String::new());
static NOTICE_REV: AtomicU64 = AtomicU64::new(0);

fn set_notice(msg: &str) {
    store::log_line(msg);
    if let Ok(mut g) = NOTICE.lock() {
        *g = msg.to_string();
    }
    NOTICE_REV.fetch_add(1, Ordering::Relaxed);
}

fn main() {
    let cfg = match store::load_config() {
        Ok(c) => c,
        Err(e) => {
            msg_box(&format!("jotsy-collect 启动失败：\n{e}"));
            return;
        }
    };
    // 调试/脚本用：jotsy-collect.exe --flush 立即推一次（结果写进日志，退出码 0 成功 / 1 失败）
    if std::env::args().any(|a| a == "--flush") {
        match flush(&cfg) {
            Ok(m) => {
                store::log_line(&format!("命令行 flush 成功: {m}"));
                std::process::exit(0);
            }
            Err(e) => {
                store::log_line(&format!("命令行 flush 失败: {e}"));
                std::process::exit(1);
            }
        }
    }
    store::log_line("启动桌面版");
    hotkey_thread();
    scheduler_thread(cfg.clone());

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("jotsy 随手收集")
            .with_inner_size([600.0, 740.0])
            .with_min_inner_size([440.0, 520.0]),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "jotsy 随手收集",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, cfg)) as Box<dyn eframe::App>)),
    );
}

fn msg_box(text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let title: Vec<u16> = "jotsy 随手收集".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        winapi::um::winuser::MessageBoxW(null_mut(), wide.as_ptr(), title.as_ptr(), winapi::um::winuser::MB_OK | winapi::um::winuser::MB_ICONERROR);
    }
}

// ───────────────────────── 后台线程 ─────────────────────────

#[derive(Clone, Copy, Debug)]
struct Hotkey {
    mods: u32,
    vk: u32,
}

fn key_to_vk(tok: &str) -> Option<u32> {
    let up = tok.to_ascii_uppercase();
    if up.len() == 1 {
        let c = up.as_bytes()[0];
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(c as u32);
        }
    }
    Some(match up.as_str() {
        "SPACE" => 0x20,
        "PAGEUP" => 0x21,
        "PAGEDOWN" => 0x22,
        "END" => 0x23,
        "HOME" => 0x24,
        "LEFT" => 0x25,
        "UP" => 0x26,
        "RIGHT" => 0x27,
        "DOWN" => 0x28,
        "INSERT" => 0x2D,
        "DELETE" => 0x2E,
        "F1" => 0x70,
        "F2" => 0x71,
        "F3" => 0x72,
        "F4" => 0x73,
        "F5" => 0x74,
        "F6" => 0x75,
        "F7" => 0x76,
        "F8" => 0x77,
        "F9" => 0x78,
        "F10" => 0x79,
        "F11" => 0x7A,
        "F12" => 0x7B,
        _ => return None,
    })
}

/// 解析 "Ctrl+Alt+J" 这类快捷键字符串；至少一个修饰键 + 一个主键。
fn parse_hotkey(s: &str) -> Option<Hotkey> {
    use winapi::um::winuser::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
    let mut mods = 0u32;
    let mut vk: Option<u32> = None;
    for part in s.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL as u32,
            "alt" => mods |= MOD_ALT as u32,
            "shift" => mods |= MOD_SHIFT as u32,
            "win" => mods |= MOD_WIN as u32,
            _ => {
                if vk.is_some() {
                    return None;
                }
                vk = Some(key_to_vk(part)?);
            }
        }
    }
    if mods == 0 {
        return None;
    }
    Some(Hotkey { mods, vk: vk? })
}

/// egui 的按键 -> 存进配置的名字（都能被 key_to_vk 解析回来）
fn egui_key_name(key: egui::Key) -> Option<&'static str> {
    use egui::Key::*;
    Some(match key {
        A => "A", B => "B", C => "C", D => "D", E => "E", F => "F", G => "G", H => "H", I => "I",
        J => "J", K => "K", L => "L", M => "M", N => "N", O => "O", P => "P", Q => "Q", R => "R",
        S => "S", T => "T", U => "U", V => "V", W => "W", X => "X", Y => "Y", Z => "Z",
        Num0 => "0", Num1 => "1", Num2 => "2", Num3 => "3", Num4 => "4",
        Num5 => "5", Num6 => "6", Num7 => "7", Num8 => "8", Num9 => "9",
        F1 => "F1", F2 => "F2", F3 => "F3", F4 => "F4", F5 => "F5", F6 => "F6",
        F7 => "F7", F8 => "F8", F9 => "F9", F10 => "F10", F11 => "F11", F12 => "F12",
        Space => "Space",
        ArrowUp => "Up", ArrowDown => "Down", ArrowLeft => "Left", ArrowRight => "Right",
        Home => "Home", End => "End", PageUp => "PageUp", PageDown => "PageDown",
        Insert => "Insert", Delete => "Delete",
        _ => return None,
    })
}

/// 试注册一下立刻注销：判断这个组合有没有被别的程序占用
fn hotkey_available(hk: Hotkey) -> bool {
    unsafe {
        let ok = winapi::um::winuser::RegisterHotKey(
            null_mut(),
            99,
            hk.mods | winapi::um::winuser::MOD_NOREPEAT as u32,
            hk.vk,
        );
        if ok != 0 {
            winapi::um::winuser::UnregisterHotKey(null_mut(), 99);
            true
        } else {
            false
        }
    }
}

fn save_hotkey(combo: &str) -> Result<Config, String> {
    let hk = parse_hotkey(combo).ok_or_else(|| format!("快捷键格式不支持：{combo}"))?;
    let _g = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = store::load_config()?;
    let same = parse_hotkey(&cfg.hotkey)
        .map(|c| c.mods == hk.mods && c.vk == hk.vk)
        .unwrap_or(false);
    if !same {
        if !hotkey_available(hk) {
            return Err(format!("{combo} 被别的软件占用了，换一个组合"));
        }
        cfg.hotkey = combo.to_string();
        store::save_config(&cfg)?;
        store::log_line(&format!("快捷键改为 {combo}"));
    }
    Ok(cfg)
}

fn save_timeline(on: bool) -> Result<Config, String> {
    let _g = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = store::load_config()?;
    if cfg.timeline != on {
        cfg.timeline = on;
        store::save_config(&cfg)?;
        store::log_line(&format!("推送时间线：{}", if on { "带上" } else { "不带" }));
    }
    Ok(cfg)
}

/// 快捷键线程：每 120ms 看一次 config 里的 hotkey，变了就注销旧的、注册新的；同时处理 WM_HOTKEY。
fn hotkey_thread() {
    thread::spawn(|| unsafe {
        use winapi::um::winuser::{
            PeekMessageW, RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT, MSG, PM_REMOVE, WM_HOTKEY,
        };
        let mut applied = String::new();
        loop {
            let want = store::load_config()
                .map(|c| c.hotkey)
                .unwrap_or_else(|_| "Ctrl+Alt+J".into());
            if want != applied {
                let first = applied.is_empty();
                let hk = parse_hotkey(&want).unwrap_or_else(|| parse_hotkey("Ctrl+Alt+J").unwrap());
                UnregisterHotKey(null_mut(), 1);
                let ok = RegisterHotKey(null_mut(), 1, hk.mods | MOD_NOREPEAT as u32, hk.vk);
                applied = want.clone();
                if ok != 0 {
                    if !first {
                        set_notice(&format!("快捷键已生效：{want}"));
                    }
                } else {
                    set_notice(&format!("快捷键 {want} 被别的软件占用了，点快捷键按钮换一个"));
                }
            }
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) > 0 {
                if msg.message == WM_HOTKEY {
                    match capture_clip() {
                        Ok(m) => set_notice(&m),
                        Err(e) => set_notice(&format!("收集失败: {e}")),
                    }
                }
            }
            thread::sleep(Duration::from_millis(120));
        }
    });
}

/// 每 20 秒看一次：有往日遗留就补推，否则过了设定时间才推。每轮重读配置，界面改时间不用重启。
fn scheduler_thread(fallback: Config) {
    thread::spawn(move || loop {
        thread::sleep(Duration::from_secs(20));
        let cur = store::load_config().unwrap_or_else(|_| fallback.clone());
        if let Some(reason) = due(&cur) {
            set_notice(&format!("{reason}，正在推送…"));
            match flush(&cur) {
                Ok(m) => set_notice(&format!("自动推送完成: {m}")),
                Err(e) => set_notice(&format!("自动推送失败: {e}")),
            }
        }
    });
}

/// 到没到推送时机：有条往日遗留（比如昨晚关机）立刻补推；否则当天过了设定时间才推。
fn due(cfg: &Config) -> Option<String> {
    let items = store::read_inbox();
    if items.is_empty() {
        return None;
    }
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    if items.iter().any(|i| i.date.as_str() < today.as_str()) {
        return Some("有往日遗留条目，补推".into());
    }
    let now_hm = chrono::Local::now().format("%H:%M").to_string();
    if now_hm.as_str() >= cfg.flush_time.as_str() {
        return Some(format!("到点 {}", cfg.flush_time));
    }
    None
}

/// 热键收集：只抓剪贴板里的纯文本，不抓标题、不抓链接
fn capture_clip() -> Result<String, String> {
    let _g = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = store::load_config()?;
    let text = arboard::Clipboard::new()
        .ok()
        .and_then(|mut c| c.get_text().ok())
        .unwrap_or_default()
        .trim()
        .to_string();
    if text.is_empty() {
        return Err("剪贴板里没有文字".into());
    }
    let now = chrono::Local::now();
    let ts = now.format("%Y-%m-%d %H:%M").to_string();
    let date = now.format("%Y-%m-%d").to_string();
    let text = clip_text(&cfg, &text);

    let mut items = store::read_inbox();
    // 3 分钟内正文完全一样，基本是手抖连按，忽略
    if items.iter().rev().any(|i| i.text == text && minutes_since(&i.ts) < 3) {
        return Ok("和刚收过的完全一样，跳过".into());
    }
    items.push(Item { ts, date, text });
    store::write_inbox(&items);
    let today = items.iter().filter(|i| i.date == now.format("%Y-%m-%d").to_string()).count();
    Ok(format!("已收集（今日第 {today} 条）"))
}

/// 界面里手动加一条纯文本，返回待推总数
fn add_manual(text: &str) -> Result<usize, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("内容不能为空".into());
    }
    let _g = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = store::load_config()?;
    let now = chrono::Local::now();
    let text = clip_text(&cfg, text);
    let mut items = store::read_inbox();
    items.push(Item {
        ts: now.format("%Y-%m-%d %H:%M").to_string(),
        date: now.format("%Y-%m-%d").to_string(),
        text,
    });
    store::write_inbox(&items);
    Ok(items.len())
}

/// text_max_chars 为 0 时不限字数，原样保存
fn clip_text(cfg: &Config, s: &str) -> String {
    if cfg.text_max_chars == 0 {
        s.to_string()
    } else {
        s.chars().take(cfg.text_max_chars).collect()
    }
}

/// 按「收集时间 + 原文」定位一条待推（序号会随热键新增/删除漂移，用内容定位更稳）。
fn find_item_pos(items: &[Item], ts: &str, text: &str) -> Option<usize> {
    items.iter().position(|i| i.ts == ts && i.text == text)
}

/// 删除指定的一条待推。
fn remove_item_by(ts: &str, text: &str) -> Result<(), String> {
    let _g = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut items = store::read_inbox();
    let pos = find_item_pos(&items, ts, text).ok_or("这条已经不在了")?;
    items.remove(pos);
    store::write_inbox(&items);
    Ok(())
}

/// 保存对某条收集的修改：
/// - 内容变了 → 按当前时间重写这条，并排到最新位置（列表最上面）
/// - 内容没变 → 什么都不动，等于放回原位
/// 返回：Ok(true) 修改了，Ok(false) 没变。
fn commit_edit(ts: &str, orig: &str, new_raw: &str) -> Result<bool, String> {
    let _g = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = store::load_config()?;
    let new_text = clip_text(&cfg, new_raw.trim());
    if new_text.trim().is_empty() {
        return Err("内容不能为空".into());
    }
    let mut items = store::read_inbox();
    let pos = find_item_pos(&items, ts, orig).ok_or("这条已经不在了")?;
    if items[pos].text == new_text {
        return Ok(false);
    }
    let now = chrono::Local::now();
    let it = Item {
        ts: now.format("%Y-%m-%d %H:%M").to_string(),
        date: now.format("%Y-%m-%d").to_string(),
        text: new_text,
    };
    items.remove(pos);
    items.push(it);
    store::write_inbox(&items);
    Ok(true)
}

fn save_flush_time(t: &str) -> Result<Config, String> {
    let t = t.trim();
    let b = t.as_bytes();
    let ok = b.len() == 5
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2] == b':'
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
        && (b[0] - b'0') * 10 + (b[1] - b'0') < 24
        && (b[3] - b'0') * 10 + (b[4] - b'0') < 60;
    if !ok {
        return Err("时间格式要 HH:MM，比如 22:30".into());
    }
    let _g = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = store::load_config()?;
    cfg.flush_time = t.to_string();
    store::save_config(&cfg)?;
    store::log_line(&format!("推送时间改为 {t}"));
    Ok(cfg)
}

fn flush(cfg: &Config) -> Result<String, String> {
    let _g = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let items = store::read_inbox();
    if items.is_empty() {
        return Ok("inbox 为空，没有要推的".into());
    }
    let (url, token) = store::resolve_conn(cfg).map_err(|e| format!("连接 jotsy 失败: {e}"))?;
    let url = ensure_jotsy_awake(cfg, &url);
    let mut mcp = mcp::Mcp::new(url, token);
    let mut groups: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    for it in &items {
        groups.entry(it.date.clone()).or_default().push(it.clone());
    }
    let mut done: Vec<String> = Vec::new();
    let mut report: Vec<String> = Vec::new();
    for (date, group) in &groups {
        match push_day(&mut mcp, date, group, cfg.timeline) {
            Ok(()) => {
                store::append_sent(group);
                for g in group {
                    done.push(item_key(g));
                }
                report.push(format!("{date} ×{}", group.len()));
            }
            // 一个日期推失败就停，后面的留着下次按顺序来
            Err(e) => {
                // 前面已成功的组要从 inbox 删掉，否则下次会把它们再推一遍（重复日记）
                let remain: Vec<Item> = items.iter().filter(|i| !done.contains(&item_key(i))).cloned().collect();
                store::write_inbox(&remain);
                return Err(format!("{e}（本次已推: {}）", if report.is_empty() { "无".into() } else { report.join("; ") }));
            }
        }
    }
    let remain: Vec<Item> = items.into_iter().filter(|i| !done.contains(&item_key(i))).collect();
    store::write_inbox(&remain);
    Ok(format!("推送完成: {}", report.join("; ")))
}

fn item_key(it: &Item) -> String {
    format!("{}|{}", it.ts, it.text)
}

/// 把同一天的条目拼成纯文本，新建一篇无标题、无标签、无天气心情的日记——正文就是收集的内容。
/// timeline 为 true 时每条前面单起一行写上收集时间 HH:MM。
fn push_day(mcp: &mut mcp::Mcp, date: &str, group: &[Item], timeline: bool) -> Result<(), String> {
    let body = group
        .iter()
        .filter(|i| !i.text.trim().is_empty())
        .map(|i| {
            if !timeline {
                return i.text.trim().to_string();
            }
            match i.ts.get(11..16) {
                Some(hm) if hm.len() == 5 => format!("{hm}\n{}", i.text.trim()),
                _ => i.text.trim().to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    if body.is_empty() {
        return Err("这一天的条目都是空的".into());
    }
    let r = mcp.call("create_diary", json!({"body": body, "date": date}))?;
    check_write_reply("create_diary", &r)
}

/// MCP 工具返回 ok:true 才算成功；明确的 ok:false / error 才算失败（不认识的格式不轻易判死，免得重试写重）。
fn check_write_reply(name: &str, reply: &str) -> Result<(), String> {
    if let Ok(v) = serde_json::from_str::<Value>(reply) {
        if v["ok"].as_bool() == Some(false) || v.get("error").is_some() {
            return Err(format!("{name} 未成功: {}", reply.chars().take(200).collect::<String>()));
        }
    }
    Ok(())
}

fn minutes_since(ts: &str) -> i64 {
    match chrono::NaiveDateTime::parse_from_str(ts, "%Y-%m-%d %H:%M") {
        Ok(t) => (chrono::Local::now().naive_local() - t).num_minutes(),
        Err(_) => 999,
    }
}

// ───────────────────────── 界面 ─────────────────────────

const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x2f, 0x6f, 0x5e);
const ACCENT_DARK: egui::Color32 = egui::Color32::from_rgb(0x24, 0x5a, 0x4c);
const MUTED: egui::Color32 = egui::Color32::from_rgb(0x6b, 0x71, 0x7b);
const DANGER: egui::Color32 = egui::Color32::from_rgb(0xb4, 0x40, 0x2c);
const WARN: egui::Color32 = egui::Color32::from_rgb(0xb4, 0x53, 0x09);

struct App {
    cfg: Config,
    items: Vec<Item>,
    text: String,
    ft_input: String,
    /// 当前 jotsy 连接状态：Ok(地址) / Err(原因)
    conn: Result<String, String>,
    show_conn: bool,
    ed_exe: String,
    ed_prefs: String,
    ed_url: String,
    ed_token: String,
    show_adv: bool,
    recording_hk: bool,
    /// 双击条目后进入的编辑态：(收集时间 ts, 原文)。内容搬回上方输入框里改，保存时按 ts+原文找回这条
    edit_src: Option<(String, String)>,
    /// 放大编辑窗口是否打开
    zoom: bool,
    notice: String,
    notice_rev: u64,
    notice_err: bool,
    last_load: Instant,
    /// poll 时探测一次的本机端点状态，UI 渲染直接读（不在渲染路径里做 TCP connect）
    endpoint_alive: bool,
    flushing: bool,
    flush_rx: Option<Receiver<Result<String, String>>>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, cfg: Config) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::Light);
        let mut visuals = egui::Visuals::light();
        visuals.panel_fill = egui::Color32::from_rgb(0xf5, 0xf4, 0xf0);
        visuals.selection.bg_fill = ACCENT;
        visuals.hyperlink_color = ACCENT_DARK;
        cc.egui_ctx.set_visuals_of(egui::Theme::Light, visuals);
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 8.0);
            style.spacing.button_padding = egui::vec2(12.0, 6.0);
        });
        Self {
            ft_input: cfg.flush_time.clone(),
            conn: store::resolve_conn(&cfg).map(|(u, _)| u),
            ed_exe: cfg.jotsy_exe.clone(),
            ed_prefs: cfg.jotsy_prefs.clone(),
            ed_url: cfg.url.clone(),
            ed_token: cfg.token.clone(),
            show_adv: false,
            recording_hk: false,
            edit_src: None,
            zoom: false,
            show_conn: false,
            cfg,
            items: store::read_inbox(),
            text: String::new(),
            notice: String::new(),
            notice_rev: NOTICE_REV.load(Ordering::Relaxed),
            notice_err: false,
            last_load: Instant::now(),
            endpoint_alive: false,
            flushing: false,
            flush_rx: None,
        }
    }

    fn toast(&mut self, msg: impl Into<String>, err: bool) {
        self.notice = msg.into();
        self.notice_err = err;
        self.notice_rev = NOTICE_REV.load(Ordering::Relaxed);
    }

    /// 每 300ms 拉一次：inbox 有没有新条目、后台线程有没有新提示、手动推送有没有结果
    fn poll(&mut self) {
        self.items = store::read_inbox();
        self.conn = store::resolve_conn(&self.cfg).map(|(u, _)| u);
        self.endpoint_alive = match &self.conn {
            Ok(u) => endpoint_open(u),
            Err(_) => false,
        };
        let rev = NOTICE_REV.load(Ordering::Relaxed);
        if rev != self.notice_rev {
            self.notice_rev = rev;
            if let Ok(g) = NOTICE.lock() {
                self.notice = g.clone();
            }
            self.notice_err = self.notice.contains("失败") || self.notice.contains("占用") || self.notice.contains("跳过");
        }
        if let Some(rx) = &self.flush_rx {
            match rx.try_recv() {
                Ok(Ok(m)) => {
                    self.flush_rx = None;
                    self.flushing = false;
                    self.toast(format!("推送完成: {m}"), false);
                }
                Ok(Err(e)) => {
                    self.flush_rx = None;
                    self.flushing = false;
                    self.toast(format!("推送失败: {e}"), true);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.flush_rx = None;
                    self.flushing = false;
                }
            }
        }
    }

    fn start_add(&mut self) {
        match add_manual(&self.text) {
            Ok(n) => {
                self.text.clear();
                self.toast(format!("已加入（待推 {n} 条），今晚一起推"), false);
            }
            Err(e) => self.toast(e, true),
        }
    }

    fn start_flush(&mut self) {
        if self.flushing {
            return;
        }
        self.flushing = true;
        let cfg = self.cfg.clone();
        let (tx, rx) = channel();
        thread::spawn(move || {
            let _ = tx.send(flush(&cfg));
        });
        self.flush_rx = Some(rx);
        self.toast("正在推送到 jotsy…", false);
    }

    fn start_save_time(&mut self) {
        match save_flush_time(&self.ft_input) {
            Ok(c) => {
                self.cfg = c;
                self.ft_input = self.cfg.flush_time.clone();
                self.toast(format!("自动推送时间已改为 {}", self.cfg.flush_time), false);
            }
            Err(e) => self.toast(e, true),
        }
    }

    fn open_conn_settings(&mut self) {
        self.ed_exe = self.cfg.jotsy_exe.clone();
        self.ed_prefs = self.cfg.jotsy_prefs.clone();
        self.ed_url = self.cfg.url.clone();
        self.ed_token = self.cfg.token.clone();
        self.show_adv = false;
        self.recording_hk = false;
        self.show_conn = true;
    }

    fn save_conn(&mut self) {
        self.cfg.conn_auto = true;
        self.cfg.jotsy_exe = self.ed_exe.trim().to_string();
        self.cfg.jotsy_prefs = self.ed_prefs.trim().to_string();
        self.cfg.url = self.ed_url.trim().to_string();
        self.cfg.token = self.ed_token.trim().to_string();
        match store::save_config(&self.cfg) {
            Ok(()) => {
                self.conn = store::resolve_conn(&self.cfg).map(|(u, _)| u);
                store::log_line("jotsy 设置已保存");
                match self.conn.clone() {
                    Ok(u) => {
                        let awake = endpoint_open(&u); // 保存设置时即时探测，低频无妨
                        if awake {
                            self.toast(format!("jotsy 设置已保存：已连上 {u}"), false);
                        } else {
                            self.toast("jotsy 设置已保存（jotsy 还没运行，推送时会自动启动它）".to_string(), false);
                        }
                    }
                    Err(e) => self.toast(format!("jotsy 设置已保存，但还没连上：{e}"), true),
                }
            }
            Err(e) => self.toast(e, true),
        }
    }

    /// 保存上方输入框里正在修改的条目：改了就按最新时间重新排入，没改放回原位
    fn commit_edit(&mut self) {
        let Some((ts, orig)) = self.edit_src.clone() else { return };
        match commit_edit(&ts, &orig, &self.text.clone()) {
            Ok(true) => {
                self.edit_src = None;
                self.text.clear();
                self.items = store::read_inbox();
                self.toast("已修改，按最新时间重新排入待推", false);
            }
            Ok(false) => {
                self.edit_src = None;
                self.text.clear();
                self.toast("内容没变，已放回原位", false);
            }
            Err(e) => self.toast(e, true),
        }
    }

    /// 在编辑态里删除这条
    fn delete_edit(&mut self) {
        let Some((ts, orig)) = self.edit_src.clone() else { return };
        match remove_item_by(&ts, &orig) {
            Ok(()) => {
                self.edit_src = None;
                self.text.clear();
                self.items = store::read_inbox();
                self.toast("已删除这条", false);
            }
            Err(e) => self.toast(e, true),
        }
    }

    /// 取消编辑：清空输入框，条目原位不动
    fn cancel_edit(&mut self) {
        self.edit_src = None;
        self.text.clear();
    }

    /// 放大编辑窗口：内容长的时候拖出来一个独立大窗口改，改的就是上方输入框那一份
    /// 开关右侧「文本编辑」面板；面板占宽后原生窗口要同步加宽/收窄，否则会挤压主界面
    fn set_zoom(&mut self, ctx: &egui::Context, on: bool) {
        if self.zoom == on {
            return;
        }
        self.zoom = on;
        let size = if on {
            egui::vec2(1060.0, 740.0)
        } else {
            egui::vec2(600.0, 740.0)
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    }

    /// 右侧「文本编辑」面板：大文本框 + 可滚动，返回 true 表示用户点了「完成」要收起
    fn zoom_panel(&mut self, ui: &mut egui::Ui) -> bool {
        if !self.zoom {
            return false;
        }
        let mut done = false;
        egui::Panel::right("zoom_edit")
            .resizable(true)
            .default_size(440.0)
            .min_size(300.0)
            .max_size(900.0)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::same(10)))
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("文本编辑")
                            .strong()
                            .size(14.0)
                            .color(egui::Color32::from_rgb(0x1f, 0x23, 0x28)),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("完成").clicked() {
                            done = true;
                        }
                    });
                });
                ui.add_space(4.0);
                // 包在 ScrollArea 里：超长文本也能滚，不会撑破面板
                egui::ScrollArea::vertical()
                    .id_salt("zoom_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::TextEdit::multiline(&mut self.text)
                            .hint_text("把想记的东西粘贴或写在这里…")
                            .desired_width(f32::INFINITY)
                            .desired_rows(20)
                            .show(ui);
                    });
            });
        done
    }

    /// 正在录制快捷键：接住下一个带 Ctrl/Alt/Shift 的组合键；Esc 取消
    fn handle_hotkey_record(&mut self, ctx: &egui::Context) {
        let events = ctx.input(|i| i.events.clone());
        for ev in events {
            if let egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } = ev {
                if key == egui::Key::Escape {
                    self.recording_hk = false;
                    self.toast("已取消重设快捷键", false);
                    return;
                }
                if !(modifiers.ctrl || modifiers.alt || modifiers.shift) {
                    self.toast("快捷键要带上 Ctrl / Alt / Shift 中的至少一个", true);
                    continue;
                }
                let Some(name) = egui_key_name(key) else {
                    self.toast("这个键不支持，换一个（字母 / 数字 / F1-F12 / 方向键等）", true);
                    continue;
                };
                let mut parts: Vec<&str> = Vec::new();
                if modifiers.ctrl {
                    parts.push("Ctrl");
                }
                if modifiers.alt {
                    parts.push("Alt");
                }
                if modifiers.shift {
                    parts.push("Shift");
                }
                parts.push(name);
                let combo = parts.join("+");
                self.recording_hk = false;
                match save_hotkey(&combo) {
                    Ok(c) => {
                        self.cfg = c;
                        self.toast(format!("快捷键已改为 {combo}"), false);
                    }
                    Err(e) => self.toast(e, true),
                }
                return;
            }
        }
    }

    /// 「jotsy 设置」弹窗：自己选 jotsy.exe；连接信息从 jotsy 本机配置自动读，不依赖 WorkBuddy / AI 工具。
    fn conn_window(&mut self, ctx: &egui::Context) {
        if !self.show_conn {
            return;
        }
        let mut open = self.show_conn;
        let mut saved = false;
        let mut close_clicked = false;
        let mut launch_clicked = false;
        let mut picked: Option<String> = None;
        egui::Window::new("jotsy 设置")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(470.0);
                ui.label(egui::RichText::new("jotsy 程序路径").size(12.5));
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 92.0).max(160.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.ed_exe)
                            .hint_text("选一下 jotsy.exe")
                            .desired_width(w),
                    );
                    if ui.button("选择程序…").clicked() {
                        let cur = self.ed_exe.clone();
                        picked = pick_exe(&cur);
                    }
                });
                let exe = self.ed_exe.trim().to_string();
                let exe_ok = !exe.is_empty() && std::path::Path::new(&exe).is_file();
                if exe.is_empty() {
                    ui.label(egui::RichText::new("还没选 jotsy 程序").color(MUTED).size(12.0));
                } else if !exe_ok {
                    ui.label(egui::RichText::new("这个路径下没找到文件，请重新选 jotsy.exe").color(WARN).size(12.0));
                } else if !exe.to_lowercase().ends_with("jotsy.exe") {
                    ui.label(egui::RichText::new("提示：选的文件名不是 jotsy.exe，确认一下别选错").color(WARN).size(12.0));
                } else {
                    ui.label(egui::RichText::new("已找到 jotsy 程序").color(ACCENT_DARK).size(12.0));
                }
                ui.add_space(4.0);
                match store::jotsy_conn(&self.ed_prefs) {
                    Ok((u, _)) => {
                        if endpoint_open(&u) { // 打开设置窗口时即时探测，低频无妨
                            ui.label(egui::RichText::new(format!("jotsy 正在运行，已连上：{u}")).color(ACCENT_DARK).size(12.0));
                        } else {
                            ui.label(egui::RichText::new("已找到 jotsy 的写入配置，但 jotsy 现在没运行").color(WARN).size(12.0));
                            ui.label(egui::RichText::new("推送时会自动启动它；也可以点下面的「启动 jotsy」。").color(MUTED).size(11.5));
                        }
                    }
                    Err(e) => {
                        ui.label(egui::RichText::new(format!("还没连上：{e}")).color(WARN).size(12.0));
                    }
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let btn = egui::Button::new(egui::RichText::new("保存").color(egui::Color32::WHITE).strong())
                        .fill(ACCENT)
                        .corner_radius(egui::CornerRadius::same(8));
                    if ui.add(btn).clicked() {
                        saved = true;
                    }
                    if ui.add_enabled(exe_ok, egui::Button::new("启动 jotsy")).clicked() {
                        launch_clicked = true;
                    }
                    if ui.button("关闭").clicked() {
                        close_clicked = true;
                    }
                });
                ui.add_space(4.0);
                egui::CollapsingHeader::new(egui::RichText::new("高级（一般不用动）").size(12.0).color(MUTED))
                    .id_salt("adv_conn")
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("jotsy 配置文件路径（留空自动找）").size(11.5));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.ed_prefs)
                                .hint_text("%APPDATA%\\CikeSeven\\Jotsy\\shared_preferences.json")
                                .desired_width(f32::INFINITY),
                        );
                        ui.label(egui::RichText::new("手动连接（自动读不到时的兜底）").size(11.5));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.ed_url)
                                .hint_text("http://127.0.0.1:38472/mcp")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut self.ed_token)
                                .password(true)
                                .hint_text("令牌")
                                .desired_width(f32::INFINITY),
                        );
                    });
            });
        if let Some(p) = picked {
            self.ed_exe = p;
        }
        if launch_clicked {
            match launch_jotsy(std::path::Path::new(self.ed_exe.trim())) {
                Ok(_) => self.toast("已启动 jotsy，等它起来后就能连上".to_string(), false),
                Err(e) => self.toast(format!("启动 jotsy 失败：{e}"), true),
            }
        }
        if saved {
            self.save_conn();
            open = false;
        }
        if close_clicked {
            open = false;
        }
        self.show_conn = open;
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.last_load.elapsed() >= Duration::from_millis(500) {
            self.last_load = Instant::now();
            self.poll();
        }
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        let ctx = ui.ctx().clone();
        if !self.recording_hk && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.zoom {
                self.set_zoom(&ctx, false);
            } else if self.edit_src.is_some() {
                self.cancel_edit();
            }
        }
        if self.recording_hk {
            self.handle_hotkey_record(&ctx);
        }

        let mut close_zoom = false;
        egui::CentralPanel::default().show(ui, |ui| {
            // 放大编辑：右侧面板（窗口已同步加宽），点了完成要收起并还原宽度
            close_zoom = self.zoom_panel(ui);
            // ── 顶部标题 ──
                ui.horizontal(|ui| {
                    ui.heading(egui::RichText::new("jotsy 随手收集").color(egui::Color32::from_rgb(0x1f, 0x23, 0x28)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::Frame::group(ui.style())
                            .fill(egui::Color32::from_rgb(0xe9, 0xf1, 0xee))
                            .stroke(egui::Stroke::NONE)
                            .corner_radius(egui::CornerRadius::same(12))
                            .inner_margin(egui::Margin::symmetric(10, 4))
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(format!("{} 条待推", self.items.len())).color(ACCENT_DARK).strong().size(12.5));
                            });
                    });
                });
                ui.label(
                    egui::RichText::new(format!("{} 抓剪贴板 · 每晚 {} 自动写进 jotsy", self.cfg.hotkey, self.cfg.flush_time))
                        .color(MUTED)
                        .size(12.5),
                );
                ui.add_space(6.0);

                // ── 添加框（双击下方条目后，这里变成这条的编辑框）──
                let editing = self.edit_src.is_some();
                let mut add_now = false;
                let mut save_edit = false;
                let mut del_edit = false;
                let mut cancel_edit = false;
                let mut open_zoom = false;
                egui::Frame::group(ui.style())
                    .fill(egui::Color32::WHITE)
                    .stroke(if editing {
                        egui::Stroke::new(1.0, WARN)
                    } else {
                        egui::Stroke::new(1.0, egui::Color32::from_rgb(0xe7, 0xe5, 0xdf))
                    })
                    .corner_radius(egui::CornerRadius::same(12))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        // 限高滚动：粘贴长文时输入框不会无限长高把下面的列表/按钮挤出窗口
                        egui::ScrollArea::vertical()
                            .id_salt("add_scroll")
                            .max_height(96.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                let resp = ui.add(
                                    egui::TextEdit::multiline(&mut self.text)
                                        .hint_text(if editing {
                                            "正在修改这条收集，改完点「保存修改」…（Ctrl+Enter 保存）"
                                        } else {
                                            "把想记的东西粘贴或写在这里…（Ctrl+Enter 添加）"
                                        })
                                        .desired_rows(4)
                                        .desired_width(f32::INFINITY),
                                );
                                let ctrl_enter = resp.has_focus()
                                    && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
                                if ctrl_enter {
                                    if editing {
                                        save_edit = true;
                                    } else {
                                        add_now = true;
                                    }
                                }
                            });
                        ui.horizontal(|ui| {
                            if !editing {
                                ui.label(egui::RichText::new("原文照存，不加标题和标签").color(MUTED).size(11.5));
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if editing {
                                    let del_b = egui::Button::new(egui::RichText::new("删除").color(DANGER).strong())
                                        .fill(egui::Color32::from_rgb(0xf7, 0xec, 0xe9))
                                        .corner_radius(egui::CornerRadius::same(8));
                                    if ui.add(del_b).clicked() {
                                        del_edit = true;
                                    }
                                    if ui.button("取消").clicked() {
                                        cancel_edit = true;
                                    }
                                    let btn = egui::Button::new(
                                        egui::RichText::new("保存修改").color(egui::Color32::WHITE).strong(),
                                    )
                                    .fill(ACCENT)
                                    .corner_radius(egui::CornerRadius::same(8))
                                    .min_size(egui::vec2(68.0, 30.0));
                                    if ui.add(btn).clicked() {
                                        save_edit = true;
                                    }
                                } else {
                                    let btn = egui::Button::new(
                                        egui::RichText::new("添加").color(egui::Color32::WHITE).strong(),
                                    )
                                    .fill(ACCENT)
                                    .corner_radius(egui::CornerRadius::same(8))
                                    .min_size(egui::vec2(68.0, 30.0));
                                    if ui.add(btn).clicked() {
                                        add_now = true;
                                    }
                                }
                                // 放大编辑按钮（四角展开图标，画出来避免字体缺字形）
                                let (ir, iresp) =
                                    ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::click());
                                let col = if iresp.hovered() { ACCENT_DARK } else { MUTED };
                                let st = egui::Stroke::new(1.6, col);
                                let r = ir.shrink(7.5);
                                let (lt, rt, lb, rb) = (r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom());
                                let l = 5.0;
                                let p = ui.painter();
                                p.line_segment([lt, lt + egui::vec2(l, 0.0)], st);
                                p.line_segment([lt, lt + egui::vec2(0.0, l)], st);
                                p.line_segment([rt, rt + egui::vec2(-l, 0.0)], st);
                                p.line_segment([rt, rt + egui::vec2(0.0, l)], st);
                                p.line_segment([lb, lb + egui::vec2(l, 0.0)], st);
                                p.line_segment([lb, lb + egui::vec2(0.0, -l)], st);
                                p.line_segment([rb, rb + egui::vec2(-l, 0.0)], st);
                                p.line_segment([rb, rb + egui::vec2(0.0, -l)], st);
                                if iresp.clone().on_hover_text("放大到独立窗口编辑").clicked() {
                                    open_zoom = true;
                                }
                            });
                        });
                    });
                if open_zoom {
                    self.set_zoom(ui.ctx(), true);
                }
                if add_now {
                    self.start_add();
                }
                if save_edit {
                    self.commit_edit();
                }
                if del_edit {
                    self.delete_edit();
                }
                if cancel_edit {
                    self.cancel_edit();
                }
                ui.add_space(8.0);

                // ── 列表 + 立即推送 ──
                let mut dbl_idx: Option<usize> = None;
                // 列表卡片吃掉剩下的高度，底部留出「推送时间 + 连接状态」卡片和状态条
                let list_h = (ui.available_height() - 268.0).max(120.0);
                egui::Frame::group(ui.style())
                    .fill(egui::Color32::WHITE)
                    .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(0xe7, 0xe5, 0xdf)))
                    .corner_radius(egui::CornerRadius::same(12))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(format!("待推 {} 条", self.items.len())).color(MUTED).size(13.0));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let btn = egui::Button::new(
                                    egui::RichText::new(if self.flushing { "推送中…" } else { "立即推送到 jotsy" })
                                        .color(ACCENT_DARK)
                                        .strong(),
                                )
                                .fill(egui::Color32::from_rgb(0xe9, 0xf1, 0xee))
                                .corner_radius(egui::CornerRadius::same(8));
                                if ui.add_enabled(!self.flushing, btn).clicked() {
                                    self.start_flush();
                                }
                            });
                        });
                        ui.add_space(2.0);
                        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height((list_h - 62.0).max(70.0)).show(ui, |ui| {
                            if self.items.is_empty() {
                                ui.add_space(24.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!("还没有收集。按 {} 抓剪贴板，或者在上边写一条。", self.cfg.hotkey))
                                            .color(MUTED)
                                            .size(13.0),
                                    );
                                    ui.label(egui::RichText::new("有收集后双击任意一条，可回到上方输入框修改或删除。").color(MUTED).size(12.0));
                                });
                                ui.add_space(24.0);
                            }
                            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
                            for (idx, it) in self.items.iter().enumerate().rev() {
                                if idx != self.items.len() - 1 {
                                    ui.separator();
                                }
                                // 整行可点：双击 = 把这条搬回上方输入框修改/删除
                                let row = ui.horizontal(|ui| {
                                    // 时间
                                    ui.vertical(|ui| {
                                        ui.add_space(1.0);
                                        ui.label(egui::RichText::new(it.ts.get(11..16).unwrap_or("")).strong().size(12.5));
                                        let day = it.ts.get(5..10).unwrap_or("");
                                        let old = it.ts.get(0..10).map(|d| d != today).unwrap_or(false);
                                        let color = if old { WARN } else { MUTED };
                                        ui.label(egui::RichText::new(day).color(color).size(11.0).strong());
                                    });
                                    ui.add_space(2.0);
                                    // 正文就是 collect 到的纯文本，不显示标题
                                    ui.vertical(|ui| {
                                        ui.set_min_width(ui.available_width());
                                        let preview = preview_text(&it.text, 120);
                                        ui.label(egui::RichText::new(preview).size(13.0));
                                    });
                                });
                                let resp = ui.interact(
                                    row.response.rect,
                                    egui::Id::unique(("collect_row", idx)),
                                    egui::Sense::click(),
                                );
                                if resp.double_clicked() {
                                    dbl_idx = Some(idx);
                                }
                                resp.on_hover_text("双击这条，回到上方输入框里修改或删除");
                            }
                        });
                    });
                if let Some(idx) = dbl_idx {
                    let grab = self
                        .items
                        .get(idx)
                        .map(|it| (it.ts.clone(), it.text.clone()));
                    if let Some((ts, txt)) = grab {
                        let hm = ts.get(11..16).unwrap_or("").to_string();
                        self.text = txt.clone();
                        self.edit_src = Some((ts, txt));
                        self.toast(format!("已调入 {hm} 的这条，改完点「保存修改」"), false);
                    }
                }
                ui.add_space(8.0);

                // ── 推送时间 ──
                egui::Frame::group(ui.style())
                    .fill(egui::Color32::WHITE)
                    .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(0xe7, 0xe5, 0xdf)))
                    .corner_radius(egui::CornerRadius::same(12))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("每天自动推送时间").color(MUTED).size(13.0));
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut self.ft_input)
                                    .desired_width(58.0)
                                    .align(egui::Align2::CENTER_CENTER),
                            );
                            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let clicked = ui.button("保存").clicked();
                            if enter || clicked {
                                self.start_save_time();
                            }
                        });
                        ui.label(egui::RichText::new("过了这个点自动推；关机错过的，第二天开机补推").color(MUTED).size(12.0));
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("收集快捷键").color(MUTED).size(13.0));
                            if self.recording_hk {
                                ui.label(egui::RichText::new("请按下新快捷键…（Esc 取消）").color(WARN).size(12.5).strong());
                            } else {
                                let b = egui::Button::new(egui::RichText::new(&self.cfg.hotkey).color(ACCENT_DARK).strong())
                                    .fill(egui::Color32::from_rgb(0xe9, 0xf1, 0xee))
                                    .corner_radius(egui::CornerRadius::same(8));
                                if ui.add(b).on_hover_text("点一下，然后按下新的组合键（要带 Ctrl / Alt / Shift）").clicked() {
                                    self.recording_hk = true;
                                    self.toast("请按下新的快捷键组合（Esc 取消）".to_string(), false);
                                }
                            }
                            if ui.small_button("默认").on_hover_text("恢复 Ctrl+Alt+J").clicked() && self.cfg.hotkey != "Ctrl+Alt+J" {
                                self.recording_hk = false;
                                match save_hotkey("Ctrl+Alt+J") {
                                    Ok(c) => {
                                        self.cfg = c;
                                        self.toast("快捷键已恢复为 Ctrl+Alt+J".to_string(), false);
                                    }
                                    Err(e) => self.toast(e, true),
                                }
                            }
                        });
                        ui.add_space(2.0);
                        let mut tl = self.cfg.timeline;
                        if ui
                            .checkbox(&mut tl, egui::RichText::new("推送时带上时间线（每条前加 HH:MM）").color(MUTED).size(13.0))
                            .changed()
                        {
                            match save_timeline(tl) {
                                Ok(c) => {
                                    self.cfg = c;
                                    self.toast(
                                        format!("推送时间线已{}", if tl { "打开" } else { "关闭" }),
                                        false,
                                    );
                                }
                                Err(e) => self.toast(e, true),
                            }
                        }
                        ui.add_space(2.0);
                        ui.separator();
                        ui.horizontal(|ui| {
                            match &self.conn {
                                Ok(_) if self.endpoint_alive => {
                                    ui.label(egui::RichText::new("jotsy：已连上").color(ACCENT_DARK).size(12.5));
                                }
                                Ok(_) => {
                                    ui.label(egui::RichText::new("jotsy：已配置（jotsy 未运行）").color(MUTED).size(12.5));
                                }
                                Err(_) => {
                                    ui.label(egui::RichText::new("jotsy：未连上").color(WARN).size(12.5).strong());
                                }
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("jotsy 设置").clicked() {
                                    self.open_conn_settings();
                                }
                            });
                        });
                        if let Err(e) = &self.conn {
                            ui.label(egui::RichText::new(e.as_str()).color(WARN).size(11.5));
                        }
                    });
                ui.add_space(8.0);

                // ── 状态条 ──
                let (text, color) = if !self.notice.is_empty() {
                    (self.notice.clone(), if self.notice_err { DANGER } else { ACCENT_DARK })
                } else {
                    ("窗口留着别关（最小化即可）；关了热键和自动推送都会停。".to_string(), MUTED)
                };
                ui.horizontal_wrapped(|ui| {
                    if self.flushing {
                        ui.spinner();
                    }
                    ui.label(egui::RichText::new(text).color(color).size(12.5));
                });
        });

        // 放大编辑面板收起时把原生窗口还原宽度
        if close_zoom {
            self.set_zoom(&ctx, false);
        }
        self.conn_window(&ctx);
    }
}

/// 本机写入端点是否开着（jotsy 在运行且写入服务已起）。
fn endpoint_open(url: &str) -> bool {
    let Some(hp) = url.split("://").nth(1).and_then(|r| r.split('/').next()) else {
        return false;
    };
    let hp = hp.replace("localhost", "127.0.0.1");
    let Ok(addr) = hp.parse::<std::net::SocketAddr>() else {
        return false;
    };
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
}

/// 启动 jotsy：分离进程（不继承句柄），后台最小化启动，不抢前台焦点。
/// 成功返回子进程 pid；窗口一出现就调 ShowWindow(SW_MINIMIZE) 把它压到任务栏。
fn launch_jotsy(p: &std::path::Path) -> Result<u32, String> {
    use std::os::windows::process::CommandExt;
    if !p.is_file() {
        return Err(format!("没找到 jotsy 程序：{}", p.display()));
    }
    let mut cmd = std::process::Command::new(p);
    if let Some(dir) = p.parent() {
        cmd.current_dir(dir);
    }
    // DETACHED_PROCESS(0x8) | CREATE_NEW_PROCESS_GROUP(0x200)：不继承父进程标准句柄、独立进程组
    cmd.creation_flags(0x0000_0008 | 0x0000_0200);
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    Ok(child.id())
}

/// 把指定 pid 的可见顶层窗口最小化（不激活）；找到了返回 true。
fn minimize_pid_windows(pid: u32) -> bool {
    use winapi::shared::minwindef::{BOOL, LPARAM, TRUE};
    use winapi::shared::windef::HWND;
    use winapi::um::winuser::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible, ShowWindow, SW_MINIMIZE};
    struct Ctx {
        pid: u32,
        found: bool,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam as *mut Ctx);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut wpid);
        if wpid == ctx.pid && IsWindowVisible(hwnd) != 0 {
            ShowWindow(hwnd, SW_MINIMIZE);
            ctx.found = true;
        }
        TRUE
    }
    let mut ctx = Ctx { pid, found: false };
    unsafe {
        EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM);
    }
    ctx.found
}

/// 推送前如果 jotsy 没开，用设置里选的 jotsy.exe 后台启动它（不弹前台、不抢焦点），最多等 15 秒。
fn ensure_jotsy_awake(cfg: &Config, url: &str) -> String {
    if endpoint_open(url) {
        return url.to_string();
    }
    let exe = cfg.jotsy_exe.trim();
    if exe.is_empty() {
        return url.to_string();
    }
    let p = std::path::Path::new(exe);
    if !p.is_file() {
        return url.to_string();
    }
    store::log_line(&format!("jotsy 没在运行，尝试后台启动: {exe}"));
    let pid = match launch_jotsy(p) {
        Ok(pid) => pid,
        Err(e) => {
            store::log_line(&format!("启动 jotsy 失败: {e}"));
            return url.to_string();
        }
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut minimized = false;
    loop {
        if !minimized && minimize_pid_windows(pid) {
            minimized = true;
            store::log_line("jotsy 窗口已压到后台（最小化）");
        }
        if endpoint_open(url) {
            store::log_line("jotsy 已启动就绪");
            break;
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(120));
    }
    if !minimized {
        // 万一窗口晚出现，起来后立刻压下去
        for _ in 0..10 {
            if minimize_pid_windows(pid) {
                store::log_line("jotsy 窗口已压到后台（最小化）");
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    url.to_string()
}

#[cfg(windows)]
fn pick_exe(initial: &str) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use winapi::um::commdlg::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let mut file: Vec<u16> = vec![0; 32768];
    let init: Vec<u16> = std::ffi::OsStr::new(initial.trim()).encode_wide().collect();
    if !init.is_empty() && init.len() < file.len() {
        file[..init.len()].copy_from_slice(&init);
    }
    let filter: Vec<u16> = "jotsy 程序 (jotsy.exe)\0jotsy.exe\0所有程序 (*.exe)\0*.exe\0\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = "选择 jotsy 程序 (jotsy.exe)"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = file.as_mut_ptr();
    ofn.nMaxFile = file.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok == 0 {
        return None;
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(0);
    if len == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&file[..len]))
}

fn preview_text(s: &str, max_chars: usize) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > max_chars {
        format!("{}…", one.chars().take(max_chars).collect::<String>())
    } else {
        one
    }
}
