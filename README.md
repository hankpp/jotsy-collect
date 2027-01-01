# jotsy 随手收集

一款绿色便携的 Windows 桌面小工具：随手把信息收集起来，到点自动批量写进 [jotsy](https://github.com/CikeSeven/Jotsy)（本地日记应用）。

单文件 exe（约 13.9 MB，Rust 编译，静态链接 CRT，无需安装运行库），双击即用；数据全部落在 exe 同级的 `jotsy-collect-data\` 文件夹，拷走 exe + 数据文件夹即可换机。

## 功能

- **随手收集**
  - 全局快捷键（默认 `Ctrl+Alt+J`，可自定义）读取剪贴板收进收集箱，无需切窗口
  - 窗口内多行文本框手动添加（Ctrl+Enter）
  - 纯收集箱：不填标签、不需要标题，原文照存
  - 3 分钟内完全相同的文本自动去重；字数不限
- **定时推送**
  - 每天到设定时间（默认 23:30）自动推送；关机错过的第二天开机补推
  - 也可点「立即推送到 jotsy」手动推
  - 同一天的收集合并成一篇**无标题、无标签、无天气心情**的纯正文日记
  - 可选「时间线」：每条前单独一行带上收集时间 `HH:MM`
  - **静默推送**：jotsy 没运行时后台自动启动它并最小化，不抢焦点、不弹前台
- **jotsy 连接**
  - 自动读取 jotsy 自己的 MCP 配置（`%APPDATA%\CikeSeven\Jotsy\shared_preferences.json`）拿端口和令牌，不依赖 WorkBuddy 或任何 AI 工具
  - 「jotsy 设置」里自行选择 `jotsy.exe` 路径；高级选项里可自定义配置文件路径、手动填地址/令牌兜底

## 使用前提

新电脑上唯一需要手动做一次的事：打开 jotsy → 设置 → MCP 服务 → 打开开关（允许写入）。这是 jotsy 自身的设置，工具无法绕过。

## 目录结构

```
├── jotsy-collect.exe        # 成品单文件程序
├── GUI界面截图.png
├── 设置弹窗截图.png
└── jotsy-collect/           # Rust 源码
    ├── Cargo.toml
    ├── .cargo/config.toml   # MSVC 静态 CRT 配置
    └── src/
        ├── main.rs          # GUI、热键、调度、推送
        ├── store.rs         # 配置/队列/日志/连接发现（便携数据目录）
        └── mcp.rs           # 极简 MCP 客户端（JSON-RPC over HTTP）
```

## 技术栈

Rust（stable-x86_64-pc-windows-msvc）· `eframe/egui 0.38` · `ureq` · `winapi`（全局热键 / 文件对话框 / 窗口控制）· `arboard`（剪贴板）· `chrono` · `serde_json`

## 隐私

所有数据只保存在本机 `jotsy-collect-data\`（config / inbox / sent / log），不上传任何服务器。
