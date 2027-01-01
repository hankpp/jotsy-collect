//! 极简 MCP 客户端：只够调 jotsy 的 Streamable HTTP 端点用。
//! 原生请求，不带 Origin 头 —— jotsy 的 MCP 服务会拒绝非白名单 Origin。

use serde_json::{json, Value};

pub struct Mcp {
    url: String,
    token: String,
    session: Option<String>,
    next_id: u64,
}

impl Mcp {
    pub fn new(url: String, token: String) -> Self {
        Self { url, token, session: None, next_id: 1 }
    }

    fn post(&self, payload: &Value) -> Result<(Value, Option<String>), String> {
        let mut req = ureq::post(&self.url)
            .timeout(std::time::Duration::from_secs(8))
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("Content-Type", "application/json")
            .set("Accept", "application/json, text/event-stream");
        if let Some(s) = &self.session {
            req = req.set("Mcp-Session-Id", s);
        }
        let resp = match req.send_string(&payload.to_string()) {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => {
                let body = r.into_string().unwrap_or_default();
                return Err(format!("HTTP {code}: {}", body.chars().take(200).collect::<String>()));
            }
            Err(e) => return Err(format!("连不上 jotsy（{e}）—— jotsy 开着吗？")),
        };
        let sid = resp.header("Mcp-Session-Id").map(|s| s.to_string());
        let raw = resp.into_string().map_err(|e| e.to_string())?;
        parse_body(&raw).map(|v| (v, sid))
    }

    fn ensure_init(&mut self) -> Result<(), String> {
        if self.session.is_some() {
            return Ok(());
        }
        let msg = json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "jotsy-collect", "version": env!("CARGO_PKG_VERSION")}
            }
        });
        let (v, sid) = self.post(&msg)?;
        if v.get("error").is_some() {
            return Err(format!("initialize 失败: {v}"));
        }
        self.session = sid.or(Some(String::new()));
        // 握手通知，服务端可能回 202 空体，失败也无所谓
        let _ = self.post(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        Ok(())
    }

    /// 调一个 jotsy 工具，返回 tools/call 里的第一段 text。
    pub fn call(&mut self, name: &str, args: Value) -> Result<String, String> {
        self.ensure_init()?;
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}});
        let (v, _) = match self.post(&msg) {
            Ok(x) => x,
            Err(e) if e.starts_with("HTTP 400") || e.starts_with("HTTP 404") => {
                // 会话可能过期，重来一次
                self.session = None;
                self.ensure_init()?;
                let id2 = self.next_id;
                self.next_id += 1;
                let m2 = json!({"jsonrpc": "2.0", "id": id2, "method": "tools/call", "params": {"name": name, "arguments": args}});
                self.post(&m2)?
            }
            Err(e) => return Err(e),
        };
        if let Some(err) = v.get("error") {
            return Err(format!("{name} 报错: {err}"));
        }
        let res = &v["result"];
        let text = res["content"][0]["text"].as_str().unwrap_or("").to_string();
        if res["isError"].as_bool() == Some(true) {
            return Err(format!("{name} 被拒: {}", text.chars().take(300).collect::<String>()));
        }
        Ok(text)
    }
}

fn parse_body(raw: &str) -> Result<Value, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok(json!({}));
    }
    // SSE 响应：取最后一个 data: 行
    if t.starts_with("event:") || t.starts_with("data:") {
        let mut last = "";
        for line in t.lines() {
            if let Some(d) = line.strip_prefix("data:") {
                if !d.trim().is_empty() {
                    last = d.trim();
                }
            }
        }
        return serde_json::from_str(last).map_err(|e| format!("SSE 解析失败: {e}"));
    }
    serde_json::from_str(t).map_err(|e| format!("响应解析失败: {e}"))
}
