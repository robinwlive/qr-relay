//! macOS 开机自启：写/删用户级 LaunchAgent。
//! 打包成 .app 后，plist 指向 .app 内的可执行文件；开发期指向 target 下的二进制。

use std::path::PathBuf;

const LABEL: &str = "com.qrrelay.display";

fn plist_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")),
    )
}

pub fn enabled() -> bool {
    plist_path().map(|p| p.exists()).unwrap_or(false)
}

pub fn set_enabled(on: bool) -> Result<(), String> {
    let path = plist_path().ok_or_else(|| "找不到 HOME 目录".to_string())?;
    if !on {
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| format!("删除 {path:?} 失败：{e}"))?;
        }
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| format!("找不到可执行文件：{e}"))?;
    let parent = path
        .parent()
        .ok_or_else(|| "LaunchAgents 路径异常".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| format!("创建 {parent:?} 失败：{e}"))?;
    let xml_exe = escape_xml(&exe.to_string_lossy());
    let body = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array><string>{xml_exe}</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><false/>
  <key>ProcessType</key><string>Interactive</string>
</dict>
</plist>
"#
    );
    std::fs::write(&path, body).map_err(|e| format!("写 {path:?} 失败：{e}"))?;
    Ok(())
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
