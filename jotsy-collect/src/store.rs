//! 本地数据：配置、inbox 队列、sent 归档、日志。
//! 全部落在 %APPDATA%\jotsy-collect\，不碰 jotsy 自己的数据目录。

use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Config {
    /// 手动连接用（自动读取 jotsy 配置失败、或关掉自动时的兜底）
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub token: String,
    #[serde(default = "d_flush_time")]
    pub flush_time: String,
    /// 每条收集文本截断字数；0 = 不限
    #[serde(default)]
    pub text_max_chars: usize,
    /// 是否自动从 jotsy 自己的配置里读端口与令牌（默认开）
    #[serde(default = "d_true")]
    pub conn_auto: bool,
    /// jotsy 程序路径（jotsy.exe），在「jotsy 设置」里自己选；推送时可用来启动 jotsy
    #[serde(default)]
    pub jotsy_exe: String,
    /// 抓剪贴板的全局快捷键，如 "Ctrl+Alt+J"（界面里可重设）
    #[serde(default = "d_hotkey")]
    pub hotkey: String,
    /// 推送时每条前是否带上收集时间（HH:MM）
    #[serde(default)]
    pub timeline: bool,
    /// jotsy 的 shared_preferences.json 路径（或所在目录）；留空 = 默认 %APPDATA%\CikeSeven\Jotsy\shared_preferences.json
    #[serde(default)]
    pub jotsy_prefs: String,
}

fn d_flush_time() -> String {
    "23:30".into()
}
fn d_true() -> bool {
    true
}
fn d_hotkey() -> String {
    "Ctrl+Alt+J".into()
}

pub fn default_config() -> Config {
    Config {
        url: String::new(),
        token: String::new(),
        flush_time: d_flush_time(),
        text_max_chars: 0,
        conn_auto: true,
        jotsy_exe: String::new(),
        hotkey: d_hotkey(),
        timeline: false,
        jotsy_prefs: String::new(),
    }
}

/// jotsy 自己的配置文件（Flutter shared_preferences），里面存着 MCP 是否开启、端口和令牌。
pub fn default_jotsy_prefs() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("CikeSeven").join("Jotsy").join("shared_preferences.json")
}

fn prefs_file(custom: &str) -> PathBuf {
    let t = custom.trim();
    if t.is_empty() {
        return default_jotsy_prefs();
    }
    let p = PathBuf::from(t);
    if p.is_dir() {
        for name in ["shared_preferences.json", "Jotsy/shared_preferences.json"] {
            let c = p.join(name);
            if c.is_file() {
                return c;
            }
        }
        return p.join("shared_preferences.json");
    }
    p
}

/// 从 jotsy 的配置文件里读 MCP 端口与令牌，拼成 (url, token)。
/// 换电脑只要装了 jotsy 并在 jotsy 里开启 MCP 服务就能自动连上，不依赖 WorkBuddy。
/// jotsy 配置缓存：GUI 每 300ms 轮询连接状态，不做缓存会反复读+解析整个 shared_preferences.json。
static JOTSY_CACHE: Mutex<Option<(SystemTime, PathBuf, Result<(String, String), String>)>> = Mutex::new(None);

pub fn jotsy_conn(custom_prefs: &str) -> Result<(String, String), String> {
    let p = prefs_file(custom_prefs);
    // 快路径：文件 mtime 和查询参数都没变，直接用缓存结果
    if let Ok(m) = fs::metadata(&p) {
        if let Ok(mtime) = m.modified() {
            if let Ok(g) = JOTSY_CACHE.lock() {
                if let Some((t, key, r)) = g.as_ref() {
                    if *t == mtime && *key == p {
                        return r.clone();
                    }
                }
            }
            let r = jotsy_conn_uncached(&p);
            if let Ok(mut g) = JOTSY_CACHE.lock() {
                *g = Some((mtime, p.clone(), r.clone()));
            }
            return r;
        }
    }
    jotsy_conn_uncached(&p)
}

fn jotsy_conn_uncached(p: &PathBuf) -> Result<(String, String), String> {
    let raw = fs::read_to_string(&p).map_err(|_| {
        format!(
            "没找到 jotsy 的配置：{}（请确认已安装并打开过 jotsy；或在「jotsy 设置 → 高级」里指定配置文件位置）",
            p.display()
        )
    })?;
    let v: serde_json::Value = serde_json::from_str(&raw).map_err(|e| format!("jotsy 配置文件解析失败: {e}"))?;
    let raw_cfg = v
        .get("flutter.app.mcp.config")
        .cloned()
        .ok_or("jotsy 里还没打开写入开关：打开 jotsy → 设置 → MCP 服务 → 打开开关（允许写入）")?;
    // Flutter shared_preferences 里可能存成 JSON 字符串，也可能直接是对象
    let cfg: serde_json::Value = match raw_cfg {
        serde_json::Value::String(s) => serde_json::from_str(&s).map_err(|e| format!("MCP 配置解析失败: {e}"))?,
        other => other,
    };
    if cfg["enabled"].as_bool() != Some(true) {
        return Err("jotsy 里还没打开写入开关：打开 jotsy → 设置 → MCP 服务 → 打开开关（允许写入）".into());
    }
    let port = cfg["port"].as_u64().or_else(|| cfg["port"].as_str().and_then(|s| s.parse().ok())).ok_or("jotsy 的 MCP 配置里没有端口")?;
    let token = cfg["token"].as_str().unwrap_or("").trim().to_string();
    if token.is_empty() {
        return Err("jotsy 的写入令牌为空：打开 jotsy → 设置 → MCP 服务 重新打开一下开关".into());
    }
    Ok((format!("http://127.0.0.1:{port}/mcp"), token))
}

/// 这次推送实际用的连接：自动读 jotsy 配置优先（令牌在 jotsy 里刷新后自动跟随），
/// 读不到再退回手动填的 url + token。
pub fn resolve_conn(cfg: &Config) -> Result<(String, String), String> {
    let auto_err = if cfg.conn_auto {
        match jotsy_conn(&cfg.jotsy_prefs) {
            Ok(c) => return Ok(c),
            Err(e) => Some(e),
        }
    } else {
        None
    };
    if !cfg.url.trim().is_empty() && !cfg.token.trim().is_empty() {
        return Ok((cfg.url.trim().to_string(), cfg.token.trim().to_string()));
    }
    Err(auto_err.unwrap_or_else(|| "还没选 jotsy 程序：点「jotsy 设置」选一下 jotsy.exe".into()))
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Item {
    /// 收集时刻，本地时间 `YYYY-MM-DD HH:MM`
    pub ts: String,
    /// 归属日期 `YYYY-MM-DD`（补推时按它落日记，不按推送时间）
    pub date: String,
    /// 收集到的纯文本（旧版数据里多余的 title/url 字段反序列化时直接忽略）
    #[serde(default)]
    pub text: String,
}

/// 数据目录优先放 exe 同级的 `jotsy-collect-data`（绿色便携，整个文件夹拷走即可）；
/// exe 所在目录不可写时才退回 %APPDATA%\jotsy-collect。
pub fn app_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let portable = dir.join("jotsy-collect-data");
            if fs::create_dir_all(&portable).is_ok() {
                return portable;
            }
        }
    }
    legacy_dir()
}

fn legacy_dir() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("jotsy-collect")
}

/// 第一次用便携版时，把旧版留在 %APPDATA%\jotsy-collect 的配置和 inbox 搬过来，免得丢掉已收集的条目。
fn migrate_from_legacy(dir: &PathBuf) {
    let old = legacy_dir();
    if old == *dir || !old.join("config.json").exists() {
        return;
    }
    let _ = fs::create_dir_all(dir);
    for name in ["config.json", "inbox.jsonl"] {
        let src = old.join(name);
        if src.exists() {
            let _ = fs::copy(&src, dir.join(name));
        }
    }
    let old_sent = old.join("sent");
    if old_sent.is_dir() {
        let new_sent = dir.join("sent");
        let _ = fs::create_dir_all(&new_sent);
        if let Ok(rd) = fs::read_dir(&old_sent) {
            for e in rd.flatten() {
                let _ = fs::copy(e.path(), new_sent.join(e.file_name()));
            }
        }
    }
}

pub fn inbox_path() -> PathBuf {
    app_dir().join("inbox.jsonl")
}
pub fn sent_path(month: &str) -> PathBuf {
    app_dir().join("sent").join(format!("{month}.jsonl"))
}
pub fn config_path() -> PathBuf {
    app_dir().join("config.json")
}

/// 读 config；没有就生成一份默认的。首次运行只会从 jotsy 自己的配置里找连接信息，
/// 不依赖 WorkBuddy 或其他 AI 工具；找不到也不报错退出，界面里提示去「jotsy 设置」选程序。
/// config 缓存：(文件 mtime, 上次解析结果)。热键线程每 120ms 轮询一次配置，
/// 有这个快路径后空闲开销从「读文件 + JSON 解析」降为一次 metadata 查询。
static CFG_CACHE: Mutex<Option<(SystemTime, Config)>> = Mutex::new(None);

pub fn load_config() -> Result<Config, String> {
    let p = config_path();
    if let Ok(m) = fs::metadata(&p) {
        let mtime = m.modified().map_err(|e| e.to_string())?;
        if let Ok(g) = CFG_CACHE.lock() {
            if let Some((t, c)) = g.as_ref() {
                if *t == mtime {
                    return Ok(c.clone());
                }
            }
        }
        let s = fs::read_to_string(&p).map_err(|e| e.to_string())?;
        let cfg = serde_json::from_str::<Config>(&s).map_err(|e| format!("{} 解析失败: {e}", p.display()))?;
        if let Ok(mut g) = CFG_CACHE.lock() {
            *g = Some((mtime, cfg.clone()));
        }
        return Ok(cfg);
    }
    // 文件不存在：走旧兜底（迁移旧数据 / 生成默认配置）
    if let Ok(s) = fs::read_to_string(&p) {
        return serde_json::from_str::<Config>(&s).map_err(|e| format!("{} 解析失败: {e}", p.display()));
    }
    let dir = app_dir();
    migrate_from_legacy(&dir);
    if let Ok(s) = fs::read_to_string(&p) {
        return serde_json::from_str::<Config>(&s).map_err(|e| format!("{} 解析失败: {e}", p.display()));
    }
    let mut cfg = default_config();
    if let Ok((url, token)) = jotsy_conn("") {
        cfg.url = url;
        cfg.token = token;
    }
    fs::create_dir_all(app_dir()).map_err(|e| e.to_string())?;
    fs::write(&p, serde_json::to_string_pretty(&cfg).unwrap()).map_err(|e| e.to_string())?;
    eprintln!("已生成默认配置: {}", p.display());
    Ok(cfg)
}

/// 写回 config.json（先写临时文件再改名）
pub fn save_config(cfg: &Config) -> Result<(), String> {
    let p = config_path();
    let _ = fs::create_dir_all(app_dir());
    let tmp = p.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(cfg).unwrap()).map_err(|e| format!("写配置失败: {e}"))?;
    fs::rename(&tmp, &p).map_err(|e| format!("写配置失败: {e}"))?;
    // 写完立刻用新值刷新缓存（避免极端情况下 mtime 未变读到旧值）
    if let Ok(m) = fs::metadata(&p) {
        if let Ok(mtime) = m.modified() {
            if let Ok(mut g) = CFG_CACHE.lock() {
                *g = Some((mtime, cfg.clone()));
            }
        }
    }
    Ok(())
}

pub fn read_inbox() -> Vec<Item> {
    let p = inbox_path();
    let Ok(s) = fs::read_to_string(&p) else { return Vec::new() };
    let mut out = Vec::new();
    for line in s.lines() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Item>(line) {
            Ok(it) => out.push(it),
            Err(e) => log_line(&format!("inbox 坏行已跳过: {e}")),
        }
    }
    out
}

/// 先写临时文件再改名，避免写到一半断电丢整个 inbox。
pub fn write_inbox(items: &[Item]) {
    let _ = fs::create_dir_all(app_dir());
    let body = items.iter().map(|i| serde_json::to_string(i).unwrap()).collect::<Vec<_>>().join("\n");
    let tmp = inbox_path().with_extension("jsonl.tmp");
    if fs::write(&tmp, body).is_ok() {
        let _ = fs::rename(&tmp, inbox_path());
    }
}

pub fn append_sent(items: &[Item]) {
    for it in items {
        let month = if it.date.len() >= 7 { &it.date[..7] } else { "unknown" };
        let p = sent_path(month);
        if let Some(dir) = p.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
            let _ = writeln!(f, "{}", serde_json::to_string(it).unwrap());
        }
    }
}

pub fn log_line(msg: &str) {
    let dir = app_dir().join("log");
    let _ = fs::create_dir_all(&dir);
    let day = chrono::Local::now().format("%Y-%m-%d").to_string();
    let line = format!("{} {}\n", chrono::Local::now().format("%H:%M:%S"), msg);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(dir.join(format!("{day}.log"))) {
        let _ = f.write_all(line.as_bytes());
    }
}
