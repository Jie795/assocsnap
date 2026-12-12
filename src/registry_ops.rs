//! Windows 关联读写：读取当前默认打开方式、写入 UserChoice（含哈希）、
//! 识别锁定项、刷新资源管理器图标。

use crate::model::{file_stem_of, normalize_path, AppCandidate, AssocInfo, SystemExt};
use base64::Engine as _;
use md5::{Digest, Md5};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, FILETIME, HANDLE, HLOCAL, WIN32_ERROR};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::System::Registry::{RegQueryInfoKeyW, RegRenameKey, HKEY, KEY_READ, KEY_WRITE};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime};
use windows::Win32::UI::Shell::{
    AssocQueryStringW, SHChangeNotify, ASSOCF_NONE, ASSOCSTR, ASSOCSTR_COMMAND,
    ASSOCSTR_EXECUTABLE, ASSOCSTR_FRIENDLYAPPNAME, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
};
use winreg::enums::*;
use winreg::{RegKey, RegValue};

const FILE_EXTS: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts";
const CLASSES: &str = r"Software\Classes";
const UX_STRING: &str =
    "User Choice set via Windows User Experience {D18B6DD5-6124-4341-9318-804003BAFA0B}";
const PROGID_PREFIX: &str = "AssocSnap.";

/// 写入关联时的错误分类。
#[derive(Debug, Clone)]
pub enum ApplyError {
    /// 关联被系统保护，无法覆写。
    Locked(String),
    /// 目标程序不存在。
    TargetMissing(String),
    /// 其它失败。
    Failed(String),
}

impl ApplyError {
    pub fn message(&self) -> String {
        match self {
            ApplyError::Locked(m) | ApplyError::TargetMissing(m) => m.clone(),
            ApplyError::Failed(m) => m.clone(),
        }
    }
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}

// ---------------------------------------------------------------------------
// 读取当前关联
// ---------------------------------------------------------------------------

/// 读取扩展名当前的默认打开方式（ProgId、可执行文件、程序名、命令行）。
pub fn read_assoc(ext: &str) -> AssocInfo {
    let mut info = AssocInfo::default();
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);

    let user_choice_path = format!("{FILE_EXTS}\\{ext}\\UserChoice");
    if let Ok(key) = hkcu.open_subkey(&user_choice_path) {
        if let Ok(pid) = key.get_value::<String, _>("ProgId") {
            let pid = pid.trim().to_string();
            if !pid.is_empty() {
                info.prog_id = Some(pid);
                info.user_choice = true;
            }
        }
    }

    if info.prog_id.is_none() {
        info.prog_id = read_class_default(&format!("{CLASSES}\\{ext}"));
    }
    if info.prog_id.is_none() {
        info.prog_id = RegKey::predef(HKEY_CLASSES_ROOT)
            .open_subkey(ext)
            .ok()
            .and_then(|k| k.get_value::<String, _>("").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }

    info.exe = assoc_query(ASSOCSTR_EXECUTABLE, ext).and_then(|s| clean_exe(&s));
    info.app_name = assoc_query(ASSOCSTR_FRIENDLYAPPNAME, ext);
    info.command = assoc_query(ASSOCSTR_COMMAND, ext);

    if info.exe.is_none() {
        if let Some(pid) = info.prog_id.clone() {
            info.exe = assoc_query(ASSOCSTR_EXECUTABLE, &pid).and_then(|s| clean_exe(&s));
            if info.command.is_none() {
                info.command = assoc_query(ASSOCSTR_COMMAND, &pid);
            }
        }
    }

    if info.app_name.is_none() {
        info.app_name = info.exe.as_deref().and_then(file_stem_of);
    }

    info
}

fn read_class_default(path: &str) -> Option<String> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(path)
        .ok()
        .and_then(|k| k.get_value::<String, _>("").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn clean_exe(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let exe = exe_from_command(s).unwrap_or_else(|| s.to_string());
    let exe = exe.trim().trim_matches('"').to_string();
    if exe.is_empty() {
        None
    } else {
        Some(exe)
    }
}

fn exe_from_command(cmd: &str) -> Option<String> {
    let s = cmd.trim();
    if s.is_empty() {
        return None;
    }
    let raw = if let Some(rest) = s.strip_prefix('"') {
        let end = rest.find('"')?;
        rest[..end].to_string()
    } else {
        // 未加引号的命令：以第一个可执行扩展名结尾处截断，这样
        // `C:\Program Files\...\chrome.exe -- "%1"` 这类路径含空格的写法也能取对。
        let lower = s.to_ascii_lowercase();
        let mut cut = None;
        for ext in [".exe", ".com", ".bat", ".cmd"] {
            if let Some(pos) = lower.rfind(ext) {
                let end = pos + ext.len();
                let next = lower[end..].trim_start().chars().next();
                if next.is_none_or(|c| !c.is_ascii_alphanumeric()) {
                    cut = Some(end);
                    break;
                }
            }
        }
        match cut {
            Some(end) => s[..end].trim().to_string(),
            None => s.split_whitespace().next().unwrap_or(s).to_string(),
        }
    };
    let expanded = crate::locator::expand_env(&raw);
    let trimmed = expanded.trim().trim_matches('"').trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// 解析 `@%SystemRoot%\system32\wmploc.dll,-102` 这类资源字符串为可读名称。
fn resolve_display_text(raw: &str) -> String {
    let text = raw.trim();
    if text.is_empty() {
        return String::new();
    }
    if text.starts_with('@') && text.contains(',') {
        use windows::Win32::UI::Shell::SHLoadIndirectString;
        let src = wide(text);
        let mut buf = vec![0u16; 512];
        if unsafe { SHLoadIndirectString(PCWSTR(src.as_ptr()), &mut buf, None) }.is_ok() {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let resolved = String::from_utf16_lossy(&buf[..end]).trim().to_string();
            if !resolved.is_empty() {
                return resolved;
            }
        }
    }
    text.to_string()
}

/// 调用 `AssocQueryStringW`。
fn assoc_query(kind: ASSOCSTR, assoc: &str) -> Option<String> {
    let assoc_w = wide(assoc);
    let mut buf: Vec<u16> = vec![0; 1024];
    for _ in 0..4 {
        let mut len: u32 = buf.len() as u32;
        let hr = unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                kind,
                PCWSTR(assoc_w.as_ptr()),
                PCWSTR::null(),
                Some(PWSTR(buf.as_mut_ptr())),
                &mut len,
            )
        };
        if hr.0 < 0 {
            return None;
        }
        let need = len as usize;
        if need > buf.len() {
            buf.resize(need + 1, 0);
            continue;
        }
        let take = need.saturating_sub(1).min(buf.len());
        let text = String::from_utf16_lossy(&buf[..take]).trim().to_string();
        if text.is_empty() {
            return None;
        }
        if hr.0 == 1 {
            buf.resize(need * 2 + 2, 0);
            continue;
        }
        return Some(text);
    }
    None
}

// ---------------------------------------------------------------------------
// 写入关联
// ---------------------------------------------------------------------------

/// 把扩展名的默认打开方式设置为 `target_exe`。
///
/// 成功时返回写入后回读到的关联信息；调用方应比对是否与目标一致。
pub fn apply_assoc(ext: &str, target_exe: &Path) -> Result<AssocInfo, ApplyError> {
    let exe = target_exe.to_path_buf();
    if !exe.is_file() {
        return Err(ApplyError::TargetMissing(format!(
            "目标程序不存在：{}",
            exe.display()
        )));
    }
    let exe_str = exe.to_string_lossy().to_string();

    let (prog_id, owned) = resolve_prog_id(ext, &exe_str);
    if owned || !prog_id_exists(&prog_id) {
        ensure_prog_id(&prog_id, &exe_str)?;
    }

    register_open_with(ext, &prog_id)?;

    // 老式（无 UserChoice 时生效）的默认值，作为兜底。
    write_class_default(ext, &prog_id)?;

    write_user_choice(ext, &prog_id)?;
    notify_assoc_changed();

    let info = read_assoc(ext);
    invalidate_lock(ext);
    Ok(info)
}

/// 仅按 ProgId 恢复（快照里没有可执行文件路径时使用）。
pub fn apply_assoc_prog_id(ext: &str, prog_id: &str) -> Result<AssocInfo, ApplyError> {
    write_user_choice(ext, prog_id)?;
    notify_assoc_changed();
    let info = read_assoc(ext);
    invalidate_lock(ext);
    Ok(info)
}

/// 强制写入：删掉受保护的 `UserChoice` 键后按正常流程重建。
///
/// Windows 11 24H2+ 的 UCPD 保护会在 `UserChoice` 键上给当前用户加一条
/// `SetValue : Deny`，但同一条 ACL 里仍然允许 `DELETE`；因此删除整键再重建
/// （重建出来的键继承父键权限，不再带 Deny）即可写入新的哈希。
/// 副作用：该扩展名原有的默认关联会被清除，由本次写入重新建立。
pub fn force_apply_assoc(ext: &str, target_exe: &Path) -> Result<AssocInfo, ApplyError> {
    delete_protected_user_choice(ext)?;
    apply_assoc(ext, target_exe)
}

/// 按 ProgId 强制写入（快照里只有 ProgId 时使用）。
pub fn force_apply_prog_id(ext: &str, prog_id: &str) -> Result<AssocInfo, ApplyError> {
    delete_protected_user_choice(ext)?;
    apply_assoc_prog_id(ext, prog_id)
}

fn delete_protected_user_choice(ext: &str) -> Result<(), ApplyError> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let parent = hkcu
        .open_subkey_with_flags(format!("{FILE_EXTS}\\{ext}"), (KEY_READ | KEY_WRITE).0)
        .map_err(|e| map_io_err(e, "无法打开 FileExts 键"))?;
    if parent.open_subkey("UserChoice").is_err() {
        return Ok(());
    }
    parent
        .delete_subkey("UserChoice")
        .map_err(|e| map_io_err(e, "无法删除受保护的 UserChoice（拒绝访问）"))
}

/// 读取 `UserChoice` 的原始值，用于强制写入前的备份/回滚。
fn raw_user_choice_values(ext: &str) -> Vec<(String, RegValue<'_>)> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let mut out = Vec::new();
    if let Ok(key) = hkcu.open_subkey(format!("{FILE_EXTS}\\{ext}\\UserChoice")) {
        for item in key.enum_values().flatten() {
            let (name, value) = item;
            if !name.is_empty() {
                let bytes = value.bytes.to_vec();
                out.push((
                    name,
                    RegValue {
                        bytes: bytes.into(),
                        vtype: value.vtype,
                    },
                ));
            }
        }
    }
    out
}

fn write_raw_user_choice(ext: &str, values: &[(String, RegValue<'_>)]) -> Result<(), ApplyError> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey(format!("{FILE_EXTS}\\{ext}\\UserChoice"))
        .map_err(|e| map_io_err(e, "无法重建 UserChoice"))?;
    for (name, value) in values {
        key.set_raw_value(name, value)
            .map_err(|e| map_io_err(e, "无法恢复 UserChoice 原始值"))?;
    }
    Ok(())
}

/// 自检：对指定扩展名做一次“强制写入 → 回滚”，验证强制模式是否真的可用。
pub fn force_probe(ext: &str) -> Result<String, String> {
    let exe = Path::new(r"C:\Windows\system32\notepad.exe");
    if !exe.is_file() {
        return Err("找不到 notepad.exe".to_string());
    }
    let original = raw_user_choice_values(ext);
    if original.is_empty() {
        return Err(format!("{ext} 没有 UserChoice，无法作为强制测试对象"));
    }
    let orig_prog = current_prog_id(ext).unwrap_or_default();

    let applied = match force_apply_assoc(ext, exe) {
        Ok(info) => info,
        Err(err) => {
            let restore = delete_protected_user_choice(ext)
                .and_then(|_| write_raw_user_choice(ext, &original))
                .map(|_| "已回滚".to_string())
                .unwrap_or_else(|e| format!("回滚失败：{}", e.message()));
            return Err(format!("强制写入失败：{}；{}", err.message(), restore));
        }
    };

    let ok = applied
        .exe
        .as_deref()
        .map(|p| normalize_path(p) == normalize_path(&exe.to_string_lossy()))
        .unwrap_or(false);

    let restore = delete_protected_user_choice(ext)
        .and_then(|_| write_raw_user_choice(ext, &original))
        .map(|_| current_prog_id(ext).unwrap_or_default());
    match restore {
        Ok(prog) => Ok(format!(
            "强制写入{}；已回滚到原 ProgId {orig_prog}（当前 {prog}）",
            if ok { "成功" } else { "后回读不一致" }
        )),
        Err(e) => Err(format!(
            "强制写入{}，但回滚失败：{}",
            if ok { "成功" } else { "后回读不一致" },
            e.message()
        )),
    }
}

/// 清除扩展名的关联（恢复到“无默认程序”）。
pub fn clear_assoc(ext: &str) -> Result<AssocInfo, ApplyError> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let uc_path = format!("{FILE_EXTS}\\{ext}\\UserChoice");
    if hkcu.open_subkey(&uc_path).is_ok() {
        hkcu.delete_subkey_all(&uc_path)
            .map_err(|e| map_io_err(e, "删除 UserChoice 失败"))?;
    }
    if let Ok(key) = hkcu.open_subkey_with_flags(format!("{CLASSES}\\{ext}"), KEY_ALL_ACCESS) {
        let _ = key.delete_value("");
    }
    notify_assoc_changed();
    invalidate_lock(ext);
    Ok(read_assoc(ext))
}

fn write_class_default(ext: &str, prog_id: &str) -> Result<(), ApplyError> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey(format!("{CLASSES}\\{ext}"))
        .map_err(|e| map_io_err(e, "写入扩展名默认 ProgId 失败"))?;
    key.set_value("", &prog_id.to_string())
        .map_err(|e| map_io_err(e, "写入扩展名默认 ProgId 失败"))?;
    Ok(())
}

fn register_open_with(ext: &str, prog_id: &str) -> Result<(), ApplyError> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey(format!("{CLASSES}\\{ext}\\OpenWithProgids"))
        .map_err(|e| map_io_err(e, "登记“打开方式”列表失败"))?;
    // REG_NONE 空值即可让 ProgId 出现在“打开方式”列表中。
    key.set_raw_value(
        prog_id,
        &winreg::RegValue {
            bytes: Default::default(),
            vtype: REG_NONE,
        },
    )
    .map_err(|e| map_io_err(e, "登记“打开方式”列表失败"))?;
    Ok(())
}

fn prog_id_exists(prog_id: &str) -> bool {
    RegKey::predef(HKEY_CLASSES_ROOT)
        .open_subkey(prog_id)
        .map(|k| k.open_subkey(r"shell\open\command").is_ok())
        .unwrap_or(false)
}

fn ensure_prog_id(prog_id: &str, exe: &str) -> Result<(), ApplyError> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey(format!("{CLASSES}\\{prog_id}"))
        .map_err(|e| map_io_err(e, "创建 ProgId 失败"))?;
    let _ = key.set_value("", &"AssocSnap 关联程序".to_string());
    let (cmd, _) = key
        .create_subkey(r"shell\open\command")
        .map_err(|e| map_io_err(e, "写入 ProgId 命令失败"))?;
    cmd.set_value("", &format!("\"{}\" \"%1\"", exe))
        .map_err(|e| map_io_err(e, "写入 ProgId 命令失败"))?;
    let (icon, _) = key
        .create_subkey("DefaultIcon")
        .map_err(|e| map_io_err(e, "写入 ProgId 图标失败"))?;
    let _ = icon.set_value("", &format!("\"{}\",0", exe));
    Ok(())
}

/// 查找可复用的 ProgId；找不到时创建 `AssocSnap.<exe 名>`。
fn resolve_prog_id(ext: &str, exe: &str) -> (String, bool) {
    let target = normalize_path(exe);

    // 1. 当前 UserChoice 或类默认值已指向目标程序，直接复用。
    if let Some(pid) = current_prog_id(ext) {
        if prog_id_matches_exe(&pid, &target) {
            return (pid, false);
        }
    }

    // 2. 在“打开方式”候选列表里找已指向目标程序的 ProgId。
    for pid in open_with_candidates(ext) {
        if prog_id_matches_exe(&pid, &target) {
            return (pid, false);
        }
    }

    // 3. 系统为“打开方式”自动生成的 Applications\<exe> ProgId。
    if let Some(name) = Path::new(exe)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
    {
        let pid = format!(r"Applications\{name}");
        if prog_id_matches_exe(&pid, &target) {
            return (pid, false);
        }
    }

    // 4. 自建 ProgId。
    let stem = file_stem_of(exe)
        .map(|s| sanitize_progid(&s))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "App".to_string());
    let mut pid = format!("{PROGID_PREFIX}{stem}");
    if prog_id_exists(&pid) && !prog_id_matches_exe(&pid, &target) {
        let suffix = short_hash(&target);
        pid = format!("{PROGID_PREFIX}{stem}.{suffix}");
    }
    (pid, true)
}

fn sanitize_progid(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(40)
        .collect()
}

fn short_hash(s: &str) -> String {
    let digest = Md5::digest(s.as_bytes());
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

fn current_prog_id(ext: &str) -> Option<String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let uc = hkcu
        .open_subkey(format!("{FILE_EXTS}\\{ext}\\UserChoice"))
        .ok()
        .and_then(|k| k.get_value::<String, _>("ProgId").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    uc.or_else(|| read_class_default(&format!("{CLASSES}\\{ext}")))
        .or_else(|| {
            RegKey::predef(HKEY_CLASSES_ROOT)
                .open_subkey(ext)
                .ok()
                .and_then(|k| k.get_value::<String, _>("").ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
}

fn open_with_candidates(ext: &str) -> Vec<String> {
    let mut out = Vec::new();
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let hkcr = RegKey::predef(HKEY_CLASSES_ROOT);
    let mut push = |key: RegKey| {
        for name in key.enum_values().flatten() {
            let pid = name.0.trim().to_string();
            if !pid.is_empty() && !out.contains(&pid) {
                out.push(pid);
            }
        }
    };
    if let Ok(key) = hkcu.open_subkey(format!("{CLASSES}\\{ext}\\OpenWithProgids")) {
        push(key);
    }
    if let Ok(key) = hkcr.open_subkey(format!("{ext}\\OpenWithProgids")) {
        push(key);
    }
    out
}

fn prog_id_matches_exe(prog_id: &str, target: &str) -> bool {
    let Some(cmd) = read_prog_id_command(prog_id) else {
        return false;
    };
    let Some(exe) = exe_from_command(&cmd) else {
        return false;
    };
    normalize_path(&exe) == target
}

fn read_prog_id_command(prog_id: &str) -> Option<String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let from_user = hkcu
        .open_subkey(format!("{CLASSES}\\{prog_id}\\shell\\open\\command"))
        .ok()
        .and_then(|k| k.get_value::<String, _>("").ok());
    from_user.or_else(|| {
        RegKey::predef(HKEY_CLASSES_ROOT)
            .open_subkey(format!("{prog_id}\\shell\\open\\command"))
            .ok()
            .and_then(|k| k.get_value::<String, _>("").ok())
    })
}

/// 写入 UserChoice（含 Windows 10/11 的校验哈希）。
fn write_user_choice(ext: &str, prog_id: &str) -> Result<(), ApplyError> {
    let sid =
        current_user_sid().ok_or_else(|| ApplyError::Failed("无法读取当前用户 SID".to_string()))?;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let path = format!("{FILE_EXTS}\\{ext}\\UserChoice");
    let mut last = String::from("写入 UserChoice 失败");

    // 哈希的时间戳按“分钟”取整；若写入过程中跨分钟则重试一次。
    for _ in 0..5 {
        let (key, _) = hkcu
            .create_subkey(&path)
            .map_err(|e| map_io_err(e, "无法写入 UserChoice（关联被保护）"))?;
        key.set_value("ProgId", &prog_id.to_string())
            .map_err(|e| map_io_err(e, "无法写入 UserChoice ProgId"))?;
        let wrote = key_last_write(&key)
            .ok_or_else(|| ApplyError::Failed("无法读取 UserChoice 时间戳".to_string()))?;
        let hash = user_choice_hash(ext, &sid, prog_id, wrote)
            .ok_or_else(|| ApplyError::Failed("计算 UserChoice 哈希失败".to_string()))?;
        key.set_value("Hash", &hash)
            .map_err(|e| map_io_err(e, "无法写入 UserChoice Hash"))?;
        drop(key);

        if let Ok(k2) = hkcu.open_subkey_with_flags(&path, KEY_READ.0) {
            if let Some(after) = key_last_write(&k2) {
                if same_minute(wrote, after) {
                    return Ok(());
                }
                last = "写入跨越分钟边界，已重试".to_string();
                continue;
            }
        }
        return Ok(());
    }
    Err(ApplyError::Failed(last))
}

fn key_last_write(key: &RegKey) -> Option<FILETIME> {
    let hkey = HKEY(key.raw_handle());
    let mut ft = FILETIME::default();
    let rc: WIN32_ERROR = unsafe {
        RegQueryInfoKeyW(
            hkey,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(&mut ft),
        )
    };
    if rc.0 == 0 {
        Some(ft)
    } else {
        None
    }
}

fn same_minute(a: FILETIME, b: FILETIME) -> bool {
    match (to_system_time(a), to_system_time(b)) {
        (Some(a), Some(b)) => {
            a.wYear == b.wYear
                && a.wMonth == b.wMonth
                && a.wDay == b.wDay
                && a.wHour == b.wHour
                && a.wMinute == b.wMinute
        }
        _ => false,
    }
}

fn to_system_time(ft: FILETIME) -> Option<windows::Win32::Foundation::SYSTEMTIME> {
    let mut st = windows::Win32::Foundation::SYSTEMTIME::default();
    unsafe { FileTimeToSystemTime(&ft, &mut st).ok()? };
    Some(st)
}

/// 计算 UserChoice 哈希（Windows 10 1803+ 算法）。
fn user_choice_hash(ext: &str, sid: &str, prog_id: &str, written: FILETIME) -> Option<String> {
    let mut st = to_system_time(written)?;
    st.wSecond = 0;
    st.wMilliseconds = 0;
    let mut truncated = FILETIME::default();
    unsafe { SystemTimeToFileTime(&st, &mut truncated).ok()? };

    let input = format!(
        "{}{}{}{:08x}{:08x}{}",
        ext, sid, prog_id, truncated.dwHighDateTime, truncated.dwLowDateTime, UX_STRING
    );
    Some(hash_string(&input.to_lowercase()))
}

fn hash_string(input: &str) -> String {
    let mut bytes: Vec<u8> = Vec::with_capacity((input.len() + 1) * 2);
    for unit in input.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes.extend_from_slice(&[0u8, 0u8]); // 含结尾 NUL

    let digest = Md5::digest(&bytes);
    // 与 Mozilla 实现一致：md5[0]、md5[1] 作为每列的乘子常量（| 1 保证非零）。
    let md5_0 = u32::from_le_bytes([digest[0], digest[1], digest[2], digest[3]]) | 1;
    let md5_1 = u32::from_le_bytes([digest[4], digest[5], digest[6], digest[7]]) | 1;

    let c0: [[u32; 5]; 2] = [
        [md5_0, 0xCF98_B111, 0x8708_5B9F, 0x12CE_B96D, 0x257E_1D83],
        [md5_1, 0xA274_16F5, 0xD383_96FF, 0x7C93_2B89, 0xBFA4_9F69],
    ];
    let c1: [[u32; 5]; 2] = [
        [md5_0, 0xEF05_69FB, 0x689B_6B9F, 0x79F8_A395, 0xC3EF_EA97],
        [md5_1, 0xC317_13DB, 0xDDCD_1F0F, 0x59C3_AF2D, 0x35BD_1EC9],
    ];

    let block_count = bytes.len() / 8;
    if block_count == 0 {
        return String::new();
    }

    let mut h0: u32 = 0;
    let mut h1: u32 = 0;
    let mut h0_acc: u32 = 0;
    let mut h1_acc: u32 = 0;

    for i in 0..block_count {
        for j in 0..2usize {
            let off = (i * 2 + j) * 4;
            let word =
                u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);

            let c0 = &c0[j];
            let c1 = &c1[j];

            h0 = h0.wrapping_add(word);
            h0 = h0.wrapping_mul(c0[0]);
            h0 = swap16(h0).wrapping_mul(c0[1]);
            h0 = swap16(h0).wrapping_mul(c0[2]);
            h0 = swap16(h0).wrapping_mul(c0[3]);
            h0 = swap16(h0).wrapping_mul(c0[4]);
            h0_acc = h0_acc.wrapping_add(h0);

            h1 = h1.wrapping_add(word);
            h1 = swap16(h1)
                .wrapping_mul(c1[1])
                .wrapping_add(h1.wrapping_mul(c1[0]));
            h1 = (h1 >> 16)
                .wrapping_mul(c1[2])
                .wrapping_add(h1.wrapping_mul(c1[3]));
            h1 = swap16(h1).wrapping_mul(c1[4]).wrapping_add(h1);
            h1_acc = h1_acc.wrapping_add(h1);
        }
    }

    let out = [h0 ^ h1, h0_acc ^ h1_acc];
    let mut raw = Vec::with_capacity(8);
    for v in out {
        raw.extend_from_slice(&v.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(raw)
}

fn swap16(v: u32) -> u32 {
    (v >> 16) | (v << 16)
}

fn current_user_sid() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let result = (|| -> Option<String> {
            let mut len: u32 = 0;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
            if len == 0 {
                return None;
            }
            let mut buf = vec![0u8; len as usize];
            GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr() as *mut c_void),
                len,
                &mut len,
            )
            .ok()?;
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            let sid = user.User.Sid;
            let mut sid_str = PWSTR::null();
            ConvertSidToStringSidW(sid, &mut sid_str).ok()?;
            let text = sid_str.to_string().ok();
            LocalFree(Some(HLOCAL(sid_str.0 as *mut c_void)));
            text
        })();
        let _ = CloseHandle(token);
        result.filter(|s| !s.is_empty())
    }
}

// ---------------------------------------------------------------------------
// 锁定检测
// ---------------------------------------------------------------------------

static LOCK_CACHE: OnceLock<Mutex<HashMap<String, LockState>>> = OnceLock::new();
static UCPD_RUNNING: OnceLock<bool> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct LockState {
    pub locked: bool,
    pub reason: String,
}

fn lock_cache() -> &'static Mutex<HashMap<String, LockState>> {
    LOCK_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 检测扩展名是否被系统锁定（组策略 / UCPD 保护 / ACL 拒绝）。
pub fn detect_lock(ext: &str) -> LockState {
    if let Some(cached) = lock_cache().lock().ok().and_then(|m| m.get(ext).cloned()) {
        return cached;
    }
    let state = detect_lock_uncached(ext);
    if let Ok(mut m) = lock_cache().lock() {
        m.insert(ext.to_string(), state.clone());
    }
    state
}

/// 清空锁定缓存（“刷新扫描”时调用）。
pub fn refresh_locks() {
    if let Ok(mut m) = lock_cache().lock() {
        m.clear();
    }
}

/// 记录一次写入失败导致的锁定。
pub fn mark_locked(ext: &str, reason: &str) {
    if let Ok(mut m) = lock_cache().lock() {
        m.insert(
            ext.to_string(),
            LockState {
                locked: true,
                reason: reason.to_string(),
            },
        );
    }
}

fn invalidate_lock(ext: &str) {
    if let Ok(mut m) = lock_cache().lock() {
        m.remove(ext);
    }
}

fn detect_lock_uncached(ext: &str) -> LockState {
    if policy_blocks_assoc_changes() {
        return LockState {
            locked: true,
            reason: "组策略禁止更改文件关联（NoFileAssociate）".to_string(),
        };
    }

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key_path = format!("{FILE_EXTS}\\{ext}");
    let key = match hkcu.open_subkey_with_flags(&key_path, (KEY_READ | KEY_WRITE).0) {
        Ok(k) => k,
        Err(e) if e.raw_os_error() == Some(5) => {
            return LockState {
                locked: true,
                reason: "当前用户无权修改该扩展名的关联".to_string(),
            };
        }
        Err(_) => {
            return LockState {
                locked: false,
                reason: String::new(),
            };
        }
    };

    // UserChoice 存在且 UCPD 保护驱动运行时，先直接探测该键是否允许写值：
    // UCPD 会给当前用户加一条 “SetValue : Deny”，此时连 KEY_SET_VALUE 都拿不到。
    if key.open_subkey("UserChoice").is_ok() {
        let uc_path = format!("{key_path}\\UserChoice");
        if hkcu
            .open_subkey_with_flags(&uc_path, KEY_SET_VALUE)
            .is_err()
        {
            return LockState {
                locked: true,
                reason: "受 Windows 用户选择保护驱动（UCPD）保护，无法改写 UserChoice".to_string(),
            };
        }
    }

    // UserChoice 存在且 UCPD 保护驱动运行时，用“改名再改回”探测是否可写。
    if ucpd_running() && key.open_subkey("UserChoice").is_ok() {
        let handle = HKEY(key.raw_handle());
        let probe = format!("_assocsnap_probe_{}", crate::storage::unix_now());
        let probe_w = wide(&probe);
        let orig_w = wide(ext);
        let renamed =
            unsafe { RegRenameKey(handle, PCWSTR::null(), PCWSTR(probe_w.as_ptr())).0 == 0 };
        if !renamed {
            return LockState {
                locked: true,
                reason: "受 Windows 用户选择保护驱动（UCPD）保护，无法改写".to_string(),
            };
        }
        // 立刻改回；失败则重试，避免留下探测名。
        let mut restored = false;
        for _ in 0..5 {
            if unsafe { RegRenameKey(handle, PCWSTR::null(), PCWSTR(orig_w.as_ptr())).0 == 0 } {
                restored = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !restored {
            return LockState {
                locked: true,
                reason: format!(
                    "探测时键名未能还原（当前名为 {}），请重新打开本工具或重启资源管理器",
                    probe
                ),
            };
        }
    }

    LockState {
        locked: false,
        reason: String::new(),
    }
}

fn policy_blocks_assoc_changes() -> bool {
    let read = |root: winreg::HKEY| -> bool {
        RegKey::predef(root)
            .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer")
            .ok()
            .and_then(|k| k.get_value::<u32, _>("NoFileAssociate").ok())
            .map(|v| v == 1)
            .unwrap_or(false)
    };
    read(HKEY_CURRENT_USER) || read(HKEY_LOCAL_MACHINE)
}

/// UCPD（用户选择保护驱动）是否在运行，Win11 22H2+ 会锁定部分扩展名。
pub fn ucpd_running() -> bool {
    *UCPD_RUNNING.get_or_init(|| {
        use windows::Win32::System::Services::{
            CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
            SC_MANAGER_CONNECT, SERVICE_RUNNING, SERVICE_STATUS,
        };
        unsafe {
            let Ok(scm) = OpenSCManagerW(None, None, SC_MANAGER_CONNECT) else {
                return false;
            };
            let name = wide("UCPD");
            let Ok(svc) = OpenServiceW(
                scm,
                PCWSTR(name.as_ptr()),
                windows::Win32::System::Services::SERVICE_QUERY_STATUS,
            ) else {
                let _ = CloseServiceHandle(scm);
                return false;
            };
            let mut status = SERVICE_STATUS::default();
            let ok = QueryServiceStatus(svc, &mut status).is_ok()
                && status.dwCurrentState == SERVICE_RUNNING;
            let _ = CloseServiceHandle(svc);
            let _ = CloseServiceHandle(scm);
            ok
        }
    })
}

/// 通知资源管理器刷新关联与图标。
pub fn notify_assoc_changed() {
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

// ---------------------------------------------------------------------------
// 「打开方式」候选程序与系统扩展名枚举
// ---------------------------------------------------------------------------

/// 枚举某个扩展名的候选打开程序：当前默认、已注册的“打开方式”、`Applications` 声明、文件类型 MRU。
///
/// Windows 10 起系统对话框（`SHOpenWithDialog`）不再允许改默认关联，因此这里给出
/// 可以直接写关联的候选列表，由应用内对话框选择。
pub fn openers_for(ext: &str) -> Vec<AppCandidate> {
    let current = read_assoc(ext);
    let mut list: Vec<AppCandidate> = Vec::new();

    if let Some(exe) = current.exe.clone() {
        list.push(AppCandidate {
            name: current.display_name(),
            exe: Some(exe),
            prog_id: current.prog_id.clone(),
            current: true,
        });
    }

    // 1) 注册表登记的“打开方式” ProgId。
    for pid in open_with_candidates(ext) {
        let Some(cmd) = read_prog_id_command(&pid) else {
            continue;
        };
        let exe = exe_from_command(&cmd);
        let name = prog_id_display_name(&pid)
            .or_else(|| exe.as_deref().and_then(file_stem_of))
            .unwrap_or_else(|| pid.clone());
        list.push(AppCandidate {
            name,
            exe,
            prog_id: Some(pid),
            current: false,
        });
    }

    // 2) 资源管理器记录的“最近使用”程序（OpenWithList）。
    if let Ok(key) =
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(format!("{FILE_EXTS}\\{ext}\\OpenWithList"))
    {
        for (value_name, _) in key.enum_values().flatten() {
            if value_name.eq_ignore_ascii_case("MRUList") {
                continue;
            }
            if let Ok(app) = key.get_value::<String, _>(&value_name) {
                let app = app.trim().to_string();
                if app.is_empty() {
                    continue;
                }
                let (exe, display) = resolve_application(&app);
                let name = display
                    .or_else(|| exe.as_deref().and_then(file_stem_of))
                    .unwrap_or_else(|| app.trim_end_matches(".exe").to_string());
                list.push(AppCandidate {
                    name,
                    exe,
                    prog_id: None,
                    current: false,
                });
            }
        }
    }

    // 3) `Applications\<exe>`：声明支持该类型的应用，或用户/系统登记过的应用。
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let Ok(apps) = RegKey::predef(root).open_subkey(format!("{CLASSES}\\Applications")) else {
            continue;
        };
        let app_names: Vec<String> = apps.enum_keys().flatten().collect();
        for app_name in app_names {
            let Ok(app) = apps.open_subkey(&app_name) else {
                continue;
            };
            let supports = app.open_subkey(format!("SupportedTypes\\{ext}")).is_ok();
            let cmd = app
                .open_subkey(r"shell\open\command")
                .ok()
                .and_then(|k| k.get_value::<String, _>("").ok());
            if !supports && cmd.is_none() {
                continue;
            }
            let exe = cmd.as_deref().and_then(exe_from_command);
            let display = application_display_name(&app)
                .or_else(|| exe.as_deref().and_then(file_stem_of))
                .or_else(|| file_stem_of(&app_name))
                .unwrap_or_else(|| app_name.clone());
            list.push(AppCandidate {
                name: display,
                exe,
                prog_id: Some(format!("Applications\\{app_name}")),
                current: false,
            });
        }
    }

    // 去重：按可执行文件路径（无法获取时按 ProgId/名称），并丢弃无法定位程序的条目。
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<AppCandidate> = Vec::new();
    for cand in list {
        let key = match cand.exe.as_deref() {
            Some(exe) if !exe.trim().is_empty() => format!("exe:{}", normalize_path(exe)),
            _ => match &cand.prog_id {
                Some(pid) => format!("pid:{}", pid.to_lowercase()),
                None => format!("name:{}", cand.name.to_lowercase()),
            },
        };
        if cand
            .exe
            .as_deref()
            .map_or(true, |exe| exe.trim().is_empty())
        {
            // 没有可执行文件就无法写入关联，直接跳过，避免出现“选了也没用”的条目。
            continue;
        }
        if seen.iter().any(|k| k == &key) {
            continue;
        }
        seen.push(key);
        out.push(cand);
    }

    out.sort_by(|a, b| {
        b.current
            .cmp(&a.current)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

fn prog_id_display_name(prog_id: &str) -> Option<String> {
    for root in [HKEY_CURRENT_USER, HKEY_CLASSES_ROOT] {
        if let Ok(key) = RegKey::predef(root).open_subkey(prog_id) {
            if let Ok(name) = key.get_value::<String, _>("") {
                let name = resolve_display_text(&name);
                if !name.is_empty() && !name.eq_ignore_ascii_case(prog_id) {
                    return Some(name);
                }
            }
        }
    }
    None
}

fn application_display_name(app: &RegKey) -> Option<String> {
    app.get_value::<String, _>("FriendlyAppName")
        .ok()
        .map(|s| resolve_display_text(&s))
        .filter(|s| !s.is_empty())
        .or_else(|| {
            app.get_value::<String, _>("")
                .ok()
                .map(|s| resolve_display_text(&s))
                .filter(|s| !s.is_empty())
        })
}

/// 把一个“程序名/路径”解析成可执行文件路径与展示名。
fn resolve_application(name: &str) -> (Option<String>, Option<String>) {
    // 1) `Applications\<name>` 的命令行。
    let prog_id = format!("Applications\\{name}");
    if let Some(cmd) = read_prog_id_command(&prog_id) {
        if let Some(exe) = exe_from_command(&cmd) {
            return (Some(exe), None);
        }
    }
    // 2) 已经是可执行文件路径。
    let path = Path::new(name);
    if path.is_absolute() && path.exists() {
        return (Some(name.to_string()), None);
    }
    // 3) 在常见目录 / PATH 中查找。
    if let Some(found) = crate::locator::locate(name) {
        return (Some(found.to_string_lossy().to_string()), None);
    }
    (None, None)
}

/// 列出系统里已注册的扩展名及其当前关联（耗时操作，应在后台线程调用）。
pub fn system_extensions() -> Vec<SystemExt> {
    let mut set: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if let Ok(key) = RegKey::predef(root).open_subkey(CLASSES) {
            for name in key.enum_keys().flatten() {
                if name.starts_with('.') {
                    set.insert(name.to_lowercase());
                }
            }
        }
    }
    if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(FILE_EXTS) {
        for name in key.enum_keys().flatten() {
            if name.starts_with('.') {
                set.insert(name.to_lowercase());
            }
        }
    }
    set.into_iter()
        .filter(|ext| crate::model::is_valid_ext(ext))
        .map(|ext| {
            let assoc = read_assoc(&ext);
            SystemExt { ext, assoc }
        })
        .collect()
}

/// 打开 Windows「默认应用」设置页（作为候选列表之外的兜底入口）。
pub fn open_default_apps_settings() {
    let _ = std::process::Command::new("explorer.exe")
        .arg("ms-settings:defaultapps")
        .spawn();
}

// ---------------------------------------------------------------------------
// 工具与自检
// ---------------------------------------------------------------------------

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn map_io_err(e: std::io::Error, context: &str) -> ApplyError {
    let code = e.raw_os_error();
    let msg = format!("{context}：{e}");
    match code {
        Some(5) => ApplyError::Locked(format!("{context}：拒绝访问（关联被保护或已锁定）")),
        _ => ApplyError::Failed(msg),
    }
}

/// 自检：验证哈希算法（与系统中已有的 UserChoice 比对）以及一次真实写入/回读。
///
/// 结果同时打印并写入数据目录下的 `selftest.log`。
pub fn self_test() -> i32 {
    use std::fmt::Write as _;

    let mut log = String::new();
    let mut failures = 0;

    let store = crate::storage::Store::discover();
    let _ = writeln!(log, "== AssocSnap 自检 ==");
    let _ = writeln!(log, "时间: {}", crate::storage::now_local_string());
    let _ = writeln!(log, "数据目录: {}", store.root().display());
    let _ = writeln!(log, "UCPD 保护驱动运行中: {}", ucpd_running());
    match current_user_sid() {
        Some(sid) => {
            let _ = writeln!(log, "当前用户 SID: {sid}");
        }
        None => {
            let _ = writeln!(log, "当前用户 SID: 读取失败");
        }
    }

    // 1. 用系统里已有的 UserChoice 校验哈希实现（只读）。
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let mut checked = 0;
    let mut matched = 0;
    if let Ok(root) = hkcu.open_subkey(FILE_EXTS) {
        for ext in root.enum_keys().flatten() {
            let Ok(uc) = root.open_subkey(format!("{ext}\\UserChoice")) else {
                continue;
            };
            let (Ok(prog_id), Ok(stored)) = (
                uc.get_value::<String, _>("ProgId"),
                uc.get_value::<String, _>("Hash"),
            ) else {
                continue;
            };
            let Some(wrote) = key_last_write(&uc) else {
                continue;
            };
            let Some(sid) = current_user_sid() else {
                continue;
            };
            let Some(computed) = user_choice_hash(&ext, &sid, &prog_id.trim(), wrote) else {
                continue;
            };
            checked += 1;
            if computed == stored.trim() {
                matched += 1;
            } else if checked <= 5 {
                let _ = writeln!(
                    log,
                    "哈希不匹配 {ext}: ProgId={prog_id} 现存={stored} 计算={computed}"
                );
            }
        }
    }
    let _ = writeln!(
        log,
        "UserChoice 哈希校验: {matched}/{checked} 与系统现有记录一致"
    );
    if checked > 0 && matched < checked {
        failures += 1;
    }

    // 2. 真实写入/回读测试（使用一次性扩展名）。
    let test_ext = ".assocsnap_selftest";
    let notepad = Path::new(&std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()))
        .join("system32\\notepad.exe");
    match apply_assoc(test_ext, &notepad) {
        Ok(info) => {
            let ok = info
                .exe
                .as_deref()
                .map(|p| normalize_path(p) == normalize_path(&notepad.to_string_lossy()))
                .unwrap_or(false);
            let _ = writeln!(
                log,
                "写入测试 {test_ext} -> {} : {}",
                notepad.display(),
                if ok { "通过" } else { "回读不一致" }
            );
            if !ok {
                failures += 1;
                let _ = writeln!(log, "  回读结果: {info:?}");
            }
        }
        Err(e) => {
            failures += 1;
            let _ = writeln!(log, "写入测试失败: {e}");
        }
    }

    // 3. 端到端：批量应用 → 生成快照 → 一键恢复（临时数据目录，不覆盖真实回滚备份）。
    let e2e_ext = ".assocsnap_e2e";
    let cmd = Path::new(&std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()))
        .join("system32\\cmd.exe");
    let tmp_root = std::env::temp_dir().join("assocsnap-selftest");
    let _ = std::fs::remove_dir_all(&tmp_root);
    let e2e_store = crate::storage::Store::at(&tmp_root);
    let e2e = (|| -> Result<String, String> {
        apply_assoc(e2e_ext, &notepad).map_err(|e| e.message())?;
        let mut config = crate::model::Config::default();
        config.add_ext(e2e_ext, "custom")?;
        let rows = crate::scanner::scan_rows(&config, None);
        let mut snapshot = crate::scanner::snapshot_from_rows(&rows, None);
        if snapshot.get(e2e_ext).is_none() {
            return Err("快照中没有测试扩展名".to_string());
        }
        snapshot = snapshot.with_meta("自检快照", "selftest", "全部");
        e2e_store
            .save_snapshot(&mut snapshot)
            .map_err(|e| format!("写多快照失败：{e}"))?;
        if e2e_store.list_snapshots().is_empty() {
            return Err("snapshots/ 下没有生成快照文件".to_string());
        }
        apply_assoc(e2e_ext, &cmd).map_err(|e| e.message())?;
        let changed = read_assoc(e2e_ext);
        let cmd_norm = crate::model::normalize_path(&cmd.to_string_lossy());
        if changed
            .exe
            .as_deref()
            .map(crate::model::normalize_path)
            .as_deref()
            != Some(cmd_norm.as_str())
        {
            return Err(format!(
                "改写为 cmd.exe 失败，回读为 {}",
                changed.display_name()
            ));
        }
        let result = crate::scanner::restore(
            &e2e_store,
            &snapshot,
            &[e2e_ext.to_string()],
            &mut |_, _| {},
        );
        if !result.report.failed.is_empty()
            || !result.report.manual.is_empty()
            || !result.report.skipped_locked.is_empty()
        {
            return Err(format!("恢复报告异常：{:?}", result.report.details()));
        }
        match &result.backup {
            Ok(path) if Path::new(path).is_file() => {}
            Ok(path) => return Err(format!("回滚备份未生成：{path}")),
            Err(e) => return Err(e.clone()),
        }
        let backups = std::fs::read_dir(e2e_store.backups_dir())
            .map(|rd| rd.filter_map(|e| e.ok()).count())
            .unwrap_or(0);
        if backups == 0 {
            return Err("backups/ 下没有生成时间戳备份".to_string());
        }
        let restored = read_assoc(e2e_ext);
        let expect = crate::model::normalize_path(&notepad.to_string_lossy());
        match restored.exe.as_deref().map(crate::model::normalize_path) {
            Some(p) if p == expect => Ok("已回滚到 notepad.exe 且生成回滚备份".to_string()),
            _ => Err(format!(
                "恢复后回读为 {}，期望 notepad.exe",
                restored.display_name()
            )),
        }
    })();
    match e2e {
        Ok(note) => {
            let _ = writeln!(log, "端到端 应用→快照→恢复: 通过（{note}）");
        }
        Err(e) => {
            failures += 1;
            let _ = writeln!(log, "端到端 应用→快照→恢复 失败: {e}");
        }
    }
    let _ = std::fs::remove_dir_all(&tmp_root);

    // 4. 清理测试痕迹。
    let _ = hkcu.delete_subkey_all(format!("{FILE_EXTS}\\{test_ext}"));
    let _ = hkcu.delete_subkey_all(format!("{FILE_EXTS}\\{e2e_ext}"));
    let _ = hkcu.delete_subkey_all(format!(r"{CLASSES}\{test_ext}"));
    let _ = hkcu.delete_subkey_all(format!(r"{CLASSES}\{e2e_ext}"));
    if let Ok(cls) = hkcu.open_subkey(CLASSES) {
        for key in cls.enum_keys().flatten() {
            if key.starts_with(PROGID_PREFIX) {
                let _ = cls.delete_subkey_all(&key);
            }
        }
    }
    notify_assoc_changed();
    let _ = writeln!(log, "清理完成：已删除测试扩展名与测试 ProgId");

    if failures == 0 {
        let _ = writeln!(log, "自检结果: 全部通过");
    } else {
        let _ = writeln!(log, "自检结果: {failures} 项失败");
    }

    print!("{log}");
    let log_path = store.root().join("selftest.log");
    match std::fs::write(&log_path, &log) {
        Ok(()) => println!("自检日志：{}", log_path.display()),
        Err(e) => eprintln!("写自检日志失败：{e}"),
    }

    if failures == 0 {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_string_is_stable() {
        // 仅验证长度与稳定性（具体值取决于输入）。
        let a = hash_string("hello user choice");
        let b = hash_string("hello user choice");
        assert_eq!(a, b);
        assert_eq!(a.len(), 12);
        assert!(a.ends_with('='));
    }

    #[test]
    fn command_parsing() {
        assert_eq!(
            exe_from_command(r#""C:\Program Files\App\app.exe" "%1""#).unwrap(),
            r"C:\Program Files\App\app.exe"
        );
        assert_eq!(
            exe_from_command(r"C:\Windows\notepad.exe %1").unwrap(),
            r"C:\Windows\notepad.exe"
        );
    }

    /// 读取真实注册表的冒烟测试：`cargo test openers_smoke -- --ignored --nocapture`。
    #[test]
    #[ignore = "依赖本机注册表，仅手动运行"]
    fn openers_smoke() {
        for ext in [".pdf", ".txt", ".png"] {
            let list = openers_for(ext);
            println!("{ext}: {} 个候选", list.len());
            for c in &list {
                println!(
                    "  - {:<24} exe={:?} prog={:?} current={}",
                    c.name, c.exe, c.prog_id, c.current
                );
            }
        }
        assert!(
            !openers_for(".pdf").is_empty(),
            "PDF 至少应有一个候选打开程序"
        );
    }
}
