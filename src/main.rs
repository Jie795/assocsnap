//! AssocSnap：Windows 默认打开方式快照管理工具。
//!
//! 无参数启动图形界面；带 `--selftest` 校验哈希与写入，带 `--dump-locked` 导出权限清单。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod locator;
mod model;
mod registry_ops;
mod scanner;
mod storage;
mod ui;

use std::io::Write as _;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--selftest") => {
            std::process::exit(registry_ops::self_test());
        }
        Some("--dump-locked") => {
            std::process::exit(dump_locked());
        }
        Some("--force-probe") => {
            let ext = args.get(1).map(String::as_str).unwrap_or(".mkv");
            let ext = crate::model::normalize_ext(ext);
            let result = registry_ops::force_probe(&ext);
            let ok = result.is_ok();
            console_out(&match result {
                Ok(msg) => format!("强制写入探测（{ext}）：{msg}\n"),
                Err(msg) => format!("强制写入探测（{ext}）失败：{msg}\n"),
            });
            std::process::exit(if ok { 0 } else { 1 });
        }
        Some("--force-apply") => {
            let ext = args.get(1).map(String::as_str).unwrap_or_default();
            let exe = args.get(2).map(String::as_str).unwrap_or_default();
            if ext.is_empty() || exe.is_empty() {
                console_out("用法: assocsnap --force-apply <扩展名> <程序路径>\n");
                std::process::exit(2);
            }
            let ext = crate::model::normalize_ext(ext);
            match registry_ops::force_apply_assoc(&ext, std::path::Path::new(exe)) {
                Ok(info) => {
                    console_out(&format!(
                        "强制写入完成：{ext} -> {}（ProgId {}）\n",
                        info.exe.as_deref().unwrap_or("未识别"),
                        info.prog_id.as_deref().unwrap_or("-")
                    ));
                    std::process::exit(0);
                }
                Err(err) => {
                    console_out(&format!(
                        "强制写入失败：{ext}：{}\n可在“管理员”命令行重试；若仍失败，说明该扩展名被 UCPD 驱动在内核层拦截。\n",
                        err.message()
                    ));
                    std::process::exit(1);
                }
            }
        }
        Some("--help" | "-h") => {
            print_help();
        }
        _ => {
            install_panic_hook();
            ui::run();
        }
    }
}

fn print_help() {
    let help = "\
AssocSnap 0.1.0 · Windows 默认打开方式快照管理

用法:
  assocsnap                  启动图形界面（自动扫描）
  assocsnap --selftest       校验 UserChoice 哈希与写入/回读，并输出自检日志
  assocsnap --dump-locked    导出当前受管扩展名的“已锁定”清单（permissions_snapshot.json）
  assocsnap --force-probe .mkv        对一个受保护扩展名做“强制写入 + 回滚”探测（不改动最终结果）
  assocsnap --force-apply .mkv C:\\path\\app.exe   强制写入受 UCPD 保护的关联（删除并重建 UserChoice）
  assocsnap --help           显示本帮助

数据目录：程序同目录（可写时），否则 %APPDATA%\\AssocSnap
";
    console_out(help);
}

/// 在 GUI 子系统（release）下把文本写到父进程控制台；没有控制台时退回标准输出。
///
/// release 版进程不带控制台，`println!` 会写进黑洞，因此这里在 AttachConsole 之后
/// 直接打开 `CONOUT$` 写入。
fn console_out(text: &str) {
    #[cfg(not(debug_assertions))]
    attach_console();

    let mut stdout = std::io::stdout();
    if stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .is_ok()
    {
        return;
    }
    // stdout 不可用（典型情况：GUI 子系统进程没有控制台句柄）时直接写控制台。
    #[cfg(not(debug_assertions))]
    if let Ok(mut con) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
        let _ = con.write_all(text.as_bytes());
        let _ = con.flush();
    }
}

#[cfg(not(debug_assertions))]
fn attach_console() {
    use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// 把当前锁定项导出为清单，供发布说明/测试记录使用。
fn dump_locked() -> i32 {
    let store = storage::Store::discover();
    let (config, _) = store.load_config();
    registry_ops::refresh_locks();

    let mut locked = Vec::new();
    for entry in &config.entries {
        let lock = registry_ops::detect_lock(&entry.ext);
        if lock.locked {
            locked.push(serde_json::json!({
                "ext": entry.ext,
                "reason": lock.reason,
            }));
        }
    }

    let manifest = serde_json::json!({
        "generated_at": storage::now_local_string(),
        "method": "组策略检测 + 权限打开 + UCPD 保护运行时对 FileExts 键的改名探测",
        "ucpd_running": registry_ops::ucpd_running(),
        "data_dir": store.root().display().to_string(),
        "locked": locked,
    });

    let path = store.root().join("permissions_snapshot.json");
    match std::fs::write(
        &path,
        serde_json::to_vec_pretty(&manifest).unwrap_or_default(),
    ) {
        Ok(()) => {
            console_out(&format!(
                "已写出 {}（锁定项 {} 个）\n",
                path.display(),
                manifest["locked"].as_array().map(Vec::len).unwrap_or(0)
            ));
            0
        }
        Err(e) => {
            console_out(&format!("写出 {} 失败：{e}\n", path.display()));
            1
        }
    }
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let path = std::env::temp_dir().join("assocsnap-panic.log");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = writeln!(f, "[{}] {info}", storage::now_local_string());
        }
        #[cfg(not(debug_assertions))]
        {
            use windows::core::PCWSTR;
            use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
            let text = format!("AssocSnap 遇到错误：\n{info}");
            let t: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let title: Vec<u16> = "AssocSnap"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                MessageBoxW(
                    None,
                    PCWSTR(t.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    MB_OK | MB_ICONERROR,
                );
            }
        }
    }));
}
