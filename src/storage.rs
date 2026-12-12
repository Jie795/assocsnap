//! 便携数据目录与 `config.json` / 多快照 / 备份文件的读写。

use crate::model::{BackupFile, Config, Snapshot, SnapshotItem, SNAPSHOT_VERSION};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::SystemInformation::GetLocalTime;

pub const CONFIG_FILE: &str = "config.json";
pub const SNAPSHOT_FILE: &str = "snapshot.json";
pub const BACKUP_FILE: &str = "backup_before_restore.json";
pub const HISTORY_DIR: &str = "snapshots";
pub const SNAPSHOTS_DIR: &str = "snapshots";
pub const BACKUP_DIR: &str = "backups";

static APP_DIR: OnceLock<PathBuf> = OnceLock::new();

/// 便携数据目录：优先可执行文件所在目录（绿色版），不可写时退回 `%APPDATA%\AssocSnap`。
#[derive(Clone)]
pub struct Store {
    root: PathBuf,
    /// 数据目录发生回退时的提示。
    pub note: Option<String>,
}

impl Store {
    pub fn discover() -> Self {
        if let Some(dir) = APP_DIR.get() {
            return Self {
                root: dir.clone(),
                note: None,
            };
        }

        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));

        if let Some(dir) = exe_dir.filter(|d| is_writable(d)) {
            let _ = APP_DIR.set(dir.clone());
            return Self {
                root: dir,
                note: None,
            };
        }

        let fallback = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("AssocSnap");
        let _ = fs::create_dir_all(&fallback);
        let note = Some(format!(
            "程序目录不可写，配置已保存到 {}",
            fallback.display()
        ));
        let _ = APP_DIR.set(fallback.clone());
        Self {
            root: fallback,
            note,
        }
    }

    /// 指定数据根目录（自检与测试使用，不走便携目录探测）。
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            note: None,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config_path(&self) -> PathBuf {
        self.root.join(CONFIG_FILE)
    }

    pub fn snapshot_path(&self) -> PathBuf {
        self.root.join(SNAPSHOT_FILE)
    }

    pub fn backup_path(&self) -> PathBuf {
        self.root.join(BACKUP_FILE)
    }

    pub fn history_dir(&self) -> PathBuf {
        self.root.join(HISTORY_DIR)
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.root.join(BACKUP_DIR)
    }

    /// 命名快照目录（每份历史快照一个 JSON 文件）。
    pub fn snapshots_dir(&self) -> PathBuf {
        self.root.join(SNAPSHOTS_DIR)
    }

    /// 读取配置；文件缺失时生成默认配置并落盘。
    pub fn load_config(&self) -> (Config, Vec<String>) {
        let mut notes = Vec::new();
        let path = self.config_path();
        match load_json::<Config>(&path) {
            Ok(Some(mut cfg)) => {
                cfg.normalize();
                (cfg, notes)
            }
            Ok(None) => {
                let cfg = Config::default();
                if let Err(e) = self.save_config(&cfg) {
                    notes.push(format!("生成默认配置失败：{e}"));
                } else {
                    notes.push(format!(
                        "首次启动：已在 {} 生成默认受管清单",
                        path.display()
                    ));
                }
                (cfg, notes)
            }
            Err(e) => {
                notes.push(format!("{e}，已改用默认受管清单"));
                let cfg = Config::default();
                let _ = self.save_config(&cfg);
                (cfg, notes)
            }
        }
    }

    pub fn save_config(&self, cfg: &Config) -> io::Result<()> {
        write_json_atomic(&self.config_path(), cfg)
    }

    /// 读取快照；不存在或损坏时返回空快照。
    pub fn load_snapshot(&self) -> (Snapshot, Vec<String>) {
        let mut notes = Vec::new();
        let path = self.snapshot_path();
        match load_json::<Snapshot>(&path) {
            Ok(Some(mut snap)) => {
                snap.version = SNAPSHOT_VERSION;
                if snap.created_at.is_empty() {
                    snap.created_at = "未记录时间".to_string();
                }
                (snap, notes)
            }
            Ok(None) => (Snapshot::default(), notes),
            Err(e) => {
                notes.push(e);
                (Snapshot::default(), notes)
            }
        }
    }

    /// 新建快照：写入 `snapshots/<id>.json`（可多份共存），同时更新当前基准 `snapshot.json`。
    pub fn save_snapshot(&self, snap: &mut Snapshot) -> io::Result<PathBuf> {
        if snap.id.trim().is_empty() {
            snap.id = format!("snap_{}", now_file_stamp());
        }
        let dir = self.history_dir();
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.json", sanitize_file_name(&snap.id)));
        write_json_atomic(&path, snap)?;
        write_json_atomic(&self.snapshot_path(), snap)?;
        Ok(path)
    }

    /// 把某份历史快照设为当前基准（只覆盖 `snapshot.json`，历史文件不动）。
    pub fn set_active_snapshot(&self, id: &str) -> io::Result<Snapshot> {
        let snap = self
            .load_snapshot_file(id)
            .ok_or_else(|| io::Error::other(format!("找不到快照 {id}")))?;
        write_json_atomic(&self.snapshot_path(), &snap)?;
        Ok(snap)
    }

    pub fn delete_snapshot(&self, id: &str) -> io::Result<()> {
        let path = self
            .history_dir()
            .join(format!("{}.json", sanitize_file_name(id)));
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    /// 读取 `snapshots/<id>.json`。
    pub fn load_snapshot_file(&self, id: &str) -> Option<Snapshot> {
        let path = self
            .history_dir()
            .join(format!("{}.json", sanitize_file_name(id)));
        load_json::<Snapshot>(&path).ok().flatten()
    }

    /// 列出全部历史快照（按创建时间倒序）；首次运行时把旧的 `snapshot.json` 迁移成一份快照。
    pub fn list_snapshots(&self) -> Vec<Snapshot> {
        self.migrate_legacy_snapshot();
        let dir = self.history_dir();
        let mut snaps: Vec<Snapshot> = fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().is_some_and(|e| e == "json"))
                    .filter_map(|p| load_json::<Snapshot>(&p).ok().flatten())
                    .collect()
            })
            .unwrap_or_default();
        snaps.sort_by(|a, b| b.created_unix.cmp(&a.created_unix));
        snaps
    }

    /// 旧版本只有 `snapshot.json`；第一次进入多快照模式时把它复制成一份历史快照。
    fn migrate_legacy_snapshot(&self) {
        let dir = self.history_dir();
        let has_history = fs::read_dir(&dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .any(|e| e.path().extension().is_some_and(|x| x == "json"))
            })
            .unwrap_or(false);
        if has_history {
            return;
        }
        let Ok(Some(mut snap)) = load_json::<Snapshot>(&self.snapshot_path()) else {
            return;
        };
        if snap.is_empty() {
            return;
        }
        snap.id = format!("snap_{}", now_file_stamp());
        if snap.name.trim().is_empty() {
            snap.name = "旧基准快照".to_string();
        }
        let _ = fs::create_dir_all(&dir);
        let path = dir.join(format!("{}.json", sanitize_file_name(&snap.id)));
        let _ = write_json_atomic(&path, &snap);
    }

    /// 操作前备份：`backups/backup_<时间戳>_<kind>.json`（多次操作互不覆盖）。
    ///
    /// `kind == "restore"` 时同时写一份兼容用的 `backup_before_restore.json`。
    pub fn write_backup(
        &self,
        kind: &str,
        note: &str,
        entries: &BTreeMap<String, SnapshotItem>,
    ) -> io::Result<PathBuf> {
        let dir = self.backups_dir();
        fs::create_dir_all(&dir)?;
        let stamp = now_file_stamp();
        let mut path = dir.join(format!("backup_{stamp}_{kind}.json"));
        let mut n = 2;
        while path.exists() {
            path = dir.join(format!("backup_{stamp}_{kind}_{n}.json"));
            n += 1;
        }
        let file = BackupFile::new(kind, note, entries.clone());
        write_json_atomic(&path, &file)?;
        if kind == "restore" {
            let _ = write_json_atomic(&self.backup_path(), &file);
        }
        self.prune_backups(60);
        Ok(path)
    }

    /// 备份只保留最近 N 份，避免无限增长。
    fn prune_backups(&self, keep: usize) {
        let dir = self.backups_dir();
        let Ok(rd) = fs::read_dir(&dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        if files.len() <= keep {
            return;
        }
        files.sort();
        let drop_count = files.len() - keep;
        for path in files.into_iter().take(drop_count) {
            let _ = fs::remove_file(path);
        }
    }
}

fn sanitize_file_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('.').to_string();
    if cleaned.is_empty() {
        format!("snap_{}", now_file_stamp())
    } else {
        cleaned
    }
}

fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(".assocsnap-write-test");
    match fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let data = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, &data)?;
    // Windows 上 fs::rename 使用 MoveFileExW(REPLACE_EXISTING)，可原子替换。
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            fs::write(path, &data)?;
            let _ = fs::remove_file(&tmp);
            Ok(())
        }
    }
}

fn load_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(None);
    }
    match serde_json::from_slice::<T>(&bytes) {
        Ok(v) => Ok(Some(v)),
        Err(e) => {
            let bad = path.with_extension(format!("corrupt-{}", now_file_stamp()));
            let _ = fs::rename(path, &bad);
            Err(format!(
                "{} 解析失败：{e}；原文件已改名为 {}",
                path.display(),
                bad.file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default()
            ))
        }
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn local_now() -> SYSTEMTIME {
    unsafe { GetLocalTime() }
}

/// 本地时间字符串：`2026-12-12 21:40:05`。
pub fn now_local_string() -> String {
    let t = local_now();
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// 文件名用的本地时间戳：`20261212_214005`。
pub fn now_file_stamp() -> String {
    let t = local_now();
    format!(
        "{:04}{:02}{:02}_{:02}{:02}{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_and_read_roundtrip() {
        let dir = std::env::temp_dir().join(format!("assocsnap-test-{}", now_file_stamp()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let cfg = Config::default();
        write_json_atomic(&path, &cfg).unwrap();
        let back: Config = load_json(&path).unwrap().unwrap();
        assert_eq!(back.entries.len(), cfg.entries.len());
        assert!(!dir.join("config.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn time_helpers_are_formatted() {
        let s = now_local_string();
        assert_eq!(s.len(), 19);
        assert!(s.starts_with("20"));
        assert_eq!(now_file_stamp().len(), 15);
    }
}
