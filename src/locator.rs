//! 定位可执行文件：缓存路径 → PATH → 注册表 App Paths → 常见安装目录。

use std::path::{Path, PathBuf};
use winreg::enums::*;
use winreg::RegKey;

/// 按文档约定的顺序定位程序；找不到返回 `None`。
pub fn locate(exe: &str) -> Option<PathBuf> {
    let cleaned = exe.trim().trim_matches('"');
    if cleaned.is_empty() {
        return None;
    }

    // 1. 快照/关联里记录的路径。
    let direct = PathBuf::from(cleaned);
    if direct.is_file() {
        return Some(direct);
    }

    // 路径中带环境变量（%ProgramFiles% 等）时展开再试。
    let expanded = expand_env(cleaned);
    if expanded != cleaned {
        let p = PathBuf::from(&expanded);
        if p.is_file() {
            return Some(p);
        }
    }

    let name = Path::new(&expanded)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())?;

    // 2. PATH。
    if let Some(p) = which(&name) {
        return Some(p);
    }

    // 3. 注册表 App Paths。
    if let Some(p) = from_app_paths(&name) {
        return Some(p);
    }

    // 4. 常见安装目录（浅层搜索）。
    for dir in common_dirs() {
        if !dir.is_dir() {
            continue;
        }
        let candidate = dir.join(&name);
        if candidate.is_file() {
            return Some(candidate);
        }
        if let Some(found) = find_named(&dir, &name, 2) {
            return Some(found);
        }
    }

    None
}

/// 展开 `%VAR%` 形式的环境变量。
pub fn expand_env(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let name = &after[..end];
            if !name.is_empty() {
                match std::env::var(name) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
                continue;
            }
        }
        // 没有成对的 %，原样保留。
        out.push('%');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let has_ext = Path::new(name).extension().is_some();
    for dir in std::env::split_paths(&path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        if !has_ext {
            let with_exe = dir.join(format!("{name}.exe"));
            if with_exe.is_file() {
                return Some(with_exe);
            }
        }
    }
    None
}

fn from_app_paths(name: &str) -> Option<PathBuf> {
    const KEY: &str = r"Microsoft\Windows\CurrentVersion\App Paths";

    let subst = |value: Option<String>| -> Option<PathBuf> {
        let v = value?.trim().trim_matches('"').to_string();
        if v.is_empty() {
            return None;
        }
        let p = PathBuf::from(expand_env(&v));
        p.is_file().then_some(p)
    };

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let mut names = vec![name.to_string()];
    if !name.to_ascii_lowercase().ends_with(".exe") {
        names.push(format!("{name}.exe"));
    }
    for key_name in names {
        for root in [&hkcu, &hklm] {
            for prefix in [
                format!(r"Software\{KEY}"),
                format!(r"Software\WOW6432Node\{KEY}"),
            ] {
                if let Ok(key) = root.open_subkey(format!(r"{prefix}\{key_name}")) {
                    if let Ok(v) = key.get_value::<String, _>("") {
                        if let Some(p) = subst(Some(v)) {
                            return Some(p);
                        }
                    }
                }
            }
        }
    }
    None
}

fn common_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push = |var: &str, sub: &str| {
        if let Some(base) = std::env::var_os(var) {
            let base = PathBuf::from(base);
            dirs.push(if sub.is_empty() { base } else { base.join(sub) });
        }
    };
    push("ProgramFiles", "");
    push("ProgramFiles(x86)", "");
    push("ProgramW6432", "");
    push("LOCALAPPDATA", "Programs");
    push("LOCALAPPDATA", "");
    push("APPDATA", "");
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        dirs.push(PathBuf::from(profile).join("scoop").join("apps"));
    }
    dirs.push(PathBuf::from(r"C:\Program Files"));
    dirs.push(PathBuf::from(r"C:\Program Files (x86)"));
    dirs.retain(|d| d.is_dir());
    dirs.dedup();
    dirs
}

/// 在目录中浅层查找同名可执行文件（最多 `depth` 层）。
fn find_named(dir: &Path, name: &str, depth: u8) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    let mut visited = 0usize;
    for entry in entries.flatten() {
        visited += 1;
        if visited > 2000 {
            break;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_file() {
            if path
                .file_name()
                .map(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
                .unwrap_or(false)
            {
                return Some(path);
            }
        } else if ft.is_dir() {
            if let Some(found) = find_named(&path, name, depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_expansion() {
        std::env::set_var("ASSOCSNAP_TEST_VAR", r"C:\Temp");
        assert_eq!(expand_env(r"%ASSOCSNAP_TEST_VAR%\x.exe"), r"C:\Temp\x.exe");
        assert_eq!(expand_env("no vars"), "no vars");
        assert_eq!(expand_env("%%"), "%%");
    }

    #[test]
    fn locates_system_notepad() {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
        let exe = format!(r"{windir}\system32\notepad.exe");
        assert!(locate(&exe).is_some());
    }
}
