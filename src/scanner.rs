//! 扫描当前关联、批量应用、快照/备份与恢复的执行逻辑（在后台线程中调用）。

use crate::locator;
use crate::model::{
    normalize_path, AssocInfo, Config, ExtEntry, OpReport, Row, Snapshot, SnapshotItem,
};
use crate::registry_ops::{self, ApplyError};
use crate::storage::Store;
use std::collections::BTreeMap;
use std::path::Path;

/// 扫描所有受管扩展名，组装主列表数据。
pub fn scan_rows(config: &Config, snapshot: Option<&Snapshot>) -> Vec<Row> {
    config
        .entries
        .iter()
        .map(|entry| scan_row(entry, snapshot))
        .collect()
}

fn scan_row(entry: &ExtEntry, snapshot: Option<&Snapshot>) -> Row {
    let lock = registry_ops::detect_lock(&entry.ext);
    let current = registry_ops::read_assoc(&entry.ext);
    let baseline = snapshot.and_then(|s| s.get(&entry.ext)).cloned();
    Row {
        ext: entry.ext.clone(),
        category: entry.category.clone(),
        current,
        baseline,
        locked: lock.locked,
        locked_reason: lock.reason,
        error: None,
    }
}

/// 读取一批扩展名的当前关联，整理成可直接落备份的条目。
pub fn capture_current(exts: &[String]) -> BTreeMap<String, SnapshotItem> {
    let mut map = BTreeMap::new();
    for ext in exts {
        let info = registry_ops::read_assoc(ext);
        if !info.is_empty() {
            map.insert(ext.clone(), SnapshotItem::from_info(&info));
        }
    }
    map
}

/// 批量应用：把勾选的扩展名统一设为目标程序；动手前先备份现场。
pub fn apply_batch(
    store: &Store,
    exts: &[String],
    target: &Path,
    progress: &mut dyn FnMut(usize, usize),
) -> OpReport {
    // 先落一份时间戳备份，记录“即将被覆盖”的现场。
    let _ = store.write_backup("apply", "批量应用前备份", &capture_current(exts));

    let mut report = OpReport::default();
    let total = exts.len();
    let target_norm = normalize_path(&target.to_string_lossy());

    for (i, ext) in exts.iter().enumerate() {
        match registry_ops::apply_assoc(ext, target) {
            Ok(info) => {
                let ok = info
                    .exe
                    .as_deref()
                    .map(|p| normalize_path(p) == target_norm)
                    .unwrap_or(false);
                if ok {
                    report.succeeded.push(ext.clone());
                } else {
                    report.failed.push((
                        ext.clone(),
                        format!("写入后回读为“{}”，与目标程序不一致", info.display_name()),
                    ));
                }
            }
            Err(ApplyError::Locked(msg)) => {
                registry_ops::mark_locked(ext, &msg);
                report.skipped_locked.push(ext.clone());
            }
            Err(ApplyError::TargetMissing(msg)) => report.manual.push((ext.clone(), msg)),
            Err(e) => report.failed.push((ext.clone(), e.message())),
        }
        progress(i + 1, total);
    }
    report
}

/// 恢复结果（含回滚备份状态）。
pub struct RestoreResult {
    pub report: OpReport,
    pub backup: Result<String, String>,
}

/// 按快照恢复给定的扩展名；恢复前把当前现场写成时间戳备份。
pub fn restore(
    store: &Store,
    snapshot: &Snapshot,
    exts: &[String],
    progress: &mut dyn FnMut(usize, usize),
) -> RestoreResult {
    let backup = store
        .write_backup("restore", "一键恢复前备份", &capture_current(exts))
        .map(|p| p.display().to_string())
        .map_err(|e| format!("写回滚备份失败：{e}"));

    let mut report = OpReport::default();
    let total = exts.len();

    for (i, ext) in exts.iter().enumerate() {
        if let Some(item) = snapshot.get(ext) {
            if let Some(lock) = locked_state(ext) {
                report.skipped_locked.push(ext.clone());
                let _ = lock;
            } else {
                match restore_one(ext, item) {
                    Ok(()) => report.succeeded.push(ext.clone()),
                    Err(RestoreFailure::Manual(msg)) => report.manual.push((ext.clone(), msg)),
                    Err(RestoreFailure::Locked(msg)) => {
                        registry_ops::mark_locked(ext, &msg);
                        report.skipped_locked.push(ext.clone());
                    }
                    Err(RestoreFailure::Failed(msg)) => report.failed.push((ext.clone(), msg)),
                }
            }
        } else {
            report
                .manual
                .push((ext.clone(), "快照里没有这一项，无法恢复".to_string()));
        }
        progress(i + 1, total);
    }

    RestoreResult { report, backup }
}

fn locked_state(ext: &str) -> Option<String> {
    let lock = registry_ops::detect_lock(ext);
    lock.locked.then_some(lock.reason)
}

pub enum RestoreFailure {
    Manual(String),
    Locked(String),
    Failed(String),
}

impl RestoreFailure {
    /// 统一取提示文本（供 UI 直接展示）。
    pub fn message(&self) -> String {
        match self {
            RestoreFailure::Manual(msg)
            | RestoreFailure::Locked(msg)
            | RestoreFailure::Failed(msg) => msg.clone(),
        }
    }
}

/// 强制恢复单个「已锁定」项：先删除 UCPD 保护的 `UserChoice` 键，再按快照重写。
pub fn force_restore_item(
    ext: &str,
    item: &crate::model::SnapshotItem,
) -> Result<(), RestoreFailure> {
    use crate::model::same_target;

    if let Some(exe) = item.exe.as_deref().filter(|s| !s.trim().is_empty()) {
        let Some(found) = locator::locate(exe) else {
            return Err(RestoreFailure::Manual(format!(
                "快照中的程序不存在：{exe}（请先安装或手动指定）"
            )));
        };
        match registry_ops::force_apply_assoc(ext, &found) {
            Ok(info) if same_target(&info, item) => Ok(()),
            Ok(info) => Err(RestoreFailure::Failed(format!(
                "回读为“{}”，与快照基准不一致",
                info.display_name()
            ))),
            Err(e) => Err(map_apply_error(e)),
        }
    } else if let Some(prog_id) = item.prog_id.as_deref().filter(|s| !s.trim().is_empty()) {
        match registry_ops::force_apply_prog_id(ext, prog_id) {
            Ok(info) if info.prog_id.as_deref() == Some(prog_id) => Ok(()),
            Ok(info) => Err(RestoreFailure::Failed(format!(
                "回读的 ProgId 为“{}”，与快照不一致",
                info.prog_id.unwrap_or_default()
            ))),
            Err(e) => Err(map_apply_error(e)),
        }
    } else {
        Err(RestoreFailure::Failed(
            "该快照项没有可恢复的程序，无法强制写入".to_string(),
        ))
    }
}

fn restore_one(ext: &str, item: &crate::model::SnapshotItem) -> Result<(), RestoreFailure> {
    use crate::model::same_target;

    if let Some(exe) = item.exe.as_deref().filter(|s| !s.trim().is_empty()) {
        let Some(found) = locator::locate(exe) else {
            return Err(RestoreFailure::Manual(format!(
                "快照中的程序不存在：{exe}（请先安装或手动指定）"
            )));
        };
        match registry_ops::apply_assoc(ext, &found) {
            Ok(info) => {
                if same_target(&info, item) {
                    Ok(())
                } else {
                    Err(RestoreFailure::Failed(format!(
                        "回读为“{}”，与快照基准不一致",
                        info.display_name()
                    )))
                }
            }
            Err(e) => Err(map_apply_error(e)),
        }
    } else if let Some(prog_id) = item.prog_id.as_deref().filter(|s| !s.trim().is_empty()) {
        match registry_ops::apply_assoc_prog_id(ext, prog_id) {
            Ok(info) => {
                if info.prog_id.as_deref() == Some(prog_id) {
                    Ok(())
                } else {
                    Err(RestoreFailure::Failed(format!(
                        "回读的 ProgId 为“{}”，与快照不一致",
                        info.prog_id.unwrap_or_default()
                    )))
                }
            }
            Err(e) => Err(map_apply_error(e)),
        }
    } else {
        // 快照记录的就是“无关联”。
        match registry_ops::clear_assoc(ext) {
            Ok(info) if info.is_empty() => Ok(()),
            Ok(_) => Err(RestoreFailure::Failed(
                "系统仍保留了默认程序，未能恢复为“无关联”".to_string(),
            )),
            Err(e) => Err(map_apply_error(e)),
        }
    }
}

fn map_apply_error(e: ApplyError) -> RestoreFailure {
    match e {
        ApplyError::Locked(msg) => RestoreFailure::Locked(msg),
        ApplyError::TargetMissing(msg) => RestoreFailure::Manual(msg),
        ApplyError::Failed(msg) => RestoreFailure::Failed(msg),
    }
}

/// 从当前行构造快照条目；`scope_exts` 为 `Some` 时只收这些扩展名（部分快照）。
pub fn snapshot_from_rows(rows: &[Row], scope_exts: Option<&[String]>) -> Snapshot {
    let mut entries = std::collections::BTreeMap::new();
    for row in rows {
        if let Some(allowed) = scope_exts {
            if !allowed.iter().any(|e| e == &row.ext) {
                continue;
            }
        }
        if let Some(item) = item_from_info(&row.current) {
            entries.insert(row.ext.clone(), item);
        }
    }
    Snapshot::new(entries)
}

fn item_from_info(info: &AssocInfo) -> Option<crate::model::SnapshotItem> {
    if info.is_empty() {
        return None;
    }
    Some(crate::model::SnapshotItem::from_info(info))
}
