//! 数据模型：分类、扩展名条目、当前关联信息、快照与界面行状态。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const CONFIG_VERSION: u32 = 1;
pub const SNAPSHOT_VERSION: u32 = 1;

/// 分类（内置 8 类，用户可改名）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Category {
    pub id: String,
    pub name: String,
}

/// 受管扩展名。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtEntry {
    pub ext: String,
    pub category: String,
}

/// 已记住的程序库（用于批量应用时快速选择）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KnownProgram {
    pub exe: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub last_used: u64,
}

/// `config.json` 结构。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub version: u32,
    pub categories: Vec<Category>,
    pub entries: Vec<ExtEntry>,
    #[serde(default)]
    pub programs: Vec<KnownProgram>,
}

impl Default for Config {
    fn default() -> Self {
        build_default_config()
    }
}

impl Config {
    /// 读取后做健壮性整理：小写化、去重、补齐分类。
    pub fn normalize(&mut self) {
        self.version = CONFIG_VERSION;

        if self.categories.is_empty() {
            self.categories = default_categories();
        }
        // 去重分类 id。
        let mut seen = std::collections::HashSet::new();
        self.categories.retain(|c| seen.insert(c.id.clone()));
        for id in [
            "text_config",
            "code_script",
            "image",
            "video",
            "audio",
            "office_doc",
            "archive",
            "custom",
        ] {
            if !self.categories.iter().any(|c| c.id == id) {
                let name = default_categories()
                    .into_iter()
                    .find(|c| c.id == id)
                    .map(|c| c.name)
                    .unwrap_or_else(|| id.to_string());
                self.categories.push(Category {
                    id: id.to_string(),
                    name,
                });
            }
        }

        let valid: std::collections::HashSet<String> =
            self.categories.iter().map(|c| c.id.clone()).collect();
        let mut seen_ext = std::collections::HashSet::new();
        let mut entries = Vec::with_capacity(self.entries.len());
        for mut e in std::mem::take(&mut self.entries) {
            e.ext = normalize_ext(&e.ext);
            if e.ext.is_empty() || !seen_ext.insert(e.ext.clone()) {
                continue;
            }
            if !valid.contains(&e.category) {
                e.category = "custom".to_string();
            }
            entries.push(e);
        }
        self.entries = entries;

        // 程序库去重（按可执行文件路径，忽略大小写）。
        let mut seen_prog = std::collections::HashSet::new();
        self.programs
            .retain(|p| !p.exe.trim().is_empty() && seen_prog.insert(p.exe.to_lowercase()));
    }

    pub fn category_name(&self, id: &str) -> String {
        self.categories
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "自定义".to_string())
    }

    pub fn has_ext(&self, ext: &str) -> bool {
        self.entries.iter().any(|e| e.ext == ext)
    }

    pub fn add_ext(&mut self, ext: &str, category: &str) -> Result<bool, String> {
        let ext = normalize_ext(ext);
        if !is_valid_ext(&ext) {
            return Err("扩展名格式无效（示例：.abc、.tar.gz 的最后一段或 .myext）".to_string());
        }
        if self.has_ext(&ext) {
            return Err(format!("{} 已在受管列表中", ext));
        }
        let category = if self.categories.iter().any(|c| c.id == category) {
            category.to_string()
        } else {
            "custom".to_string()
        };
        self.entries.push(ExtEntry { ext, category });
        Ok(true)
    }

    pub fn remove_ext(&mut self, ext: &str) {
        self.entries.retain(|e| e.ext != ext);
    }

    pub fn set_ext_category(&mut self, ext: &str, category: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.ext == ext) {
            e.category = category.to_string();
        }
    }

    /// 记住一个程序（用于批量应用下拉列表）。
    pub fn remember_program(&mut self, exe: &str, name: &str) {
        if exe.trim().is_empty() {
            return;
        }
        let key = exe.to_lowercase();
        let now = crate::storage::unix_now();
        if let Some(p) = self
            .programs
            .iter_mut()
            .find(|p| p.exe.to_lowercase() == key)
        {
            p.last_used = now;
            if p.name.is_empty() && !name.is_empty() {
                p.name = name.to_string();
            }
        } else {
            self.programs.push(KnownProgram {
                exe: exe.to_string(),
                name: name.to_string(),
                last_used: now,
            });
        }
        self.programs.sort_by(|a, b| b.last_used.cmp(&a.last_used));
        self.programs.truncate(40);
    }
}

/// 一个扩展名当前的默认关联信息。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssocInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prog_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// 关联是否来自用户选择（HKCU\...\FileExts\<ext>\UserChoice）。
    #[serde(default)]
    pub user_choice: bool,
}

impl AssocInfo {
    pub fn is_empty(&self) -> bool {
        self.prog_id.is_none() && self.exe.is_none() && self.command.is_none()
    }

    /// 界面展示用的程序名（无关联时返回“无”）。
    pub fn display_name(&self) -> String {
        if let Some(name) = self
            .app_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return name.to_string();
        }
        if let Some(exe) = self.exe.as_deref().and_then(file_stem_of) {
            return exe;
        }
        if let Some(pid) = self.prog_id.as_deref() {
            return pid.to_string();
        }
        "无关联".to_string()
    }

    pub fn display_path(&self) -> Option<&str> {
        self.exe.as_deref().or(self.command.as_deref())
    }
}

/// 快照中一条扩展名的基准记录。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prog_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

impl SnapshotItem {
    pub fn from_info(info: &AssocInfo) -> Self {
        Self {
            prog_id: info.prog_id.clone(),
            exe: info.exe.clone(),
            app_name: info.app_name.clone(),
            command: info.command.clone(),
        }
    }

    pub fn display_name(&self) -> String {
        if let Some(name) = self
            .app_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return name.to_string();
        }
        if let Some(exe) = self.exe.as_deref().and_then(file_stem_of) {
            return exe;
        }
        if let Some(pid) = self.prog_id.as_deref() {
            return pid.to_string();
        }
        "无关联".to_string()
    }

    pub fn display_path(&self) -> Option<&str> {
        self.exe.as_deref().or(self.command.as_deref())
    }
}

/// `snapshot.json` 结构（同时也是 `snapshots/<id>.json` 的结构）。
///
/// 旧版本只写 `created_at` + `entries`；`id/name/note/scope` 都带 `serde(default)`，
/// 因此旧文件照常读取。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub note: String,
    /// 作用域描述，例如「全部」「已勾选 12 项」「分类：图片」。
    #[serde(default)]
    pub scope: String,
    pub created_at: String,
    #[serde(default)]
    pub created_unix: u64,
    #[serde(default)]
    pub entries: BTreeMap<String, SnapshotItem>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            version: SNAPSHOT_VERSION,
            id: String::new(),
            name: String::new(),
            note: String::new(),
            scope: String::new(),
            created_at: String::new(),
            created_unix: 0,
            entries: BTreeMap::new(),
        }
    }
}

impl Snapshot {
    pub fn new(entries: BTreeMap<String, SnapshotItem>) -> Self {
        Self {
            version: SNAPSHOT_VERSION,
            id: String::new(),
            name: String::new(),
            note: String::new(),
            scope: String::new(),
            created_at: crate::storage::now_local_string(),
            created_unix: crate::storage::unix_now(),
            entries,
        }
    }

    /// 补齐元信息并返回自身（链式配置用）。
    pub fn with_meta(mut self, name: &str, note: &str, scope: &str) -> Self {
        self.name = name.trim().to_string();
        self.note = note.trim().to_string();
        self.scope = scope.trim().to_string();
        self
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, ext: &str) -> Option<&SnapshotItem> {
        self.entries.get(ext)
    }

    /// 界面展示用的名称：优先用户命名，其次时间。
    pub fn display_name(&self) -> String {
        let name = self.name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
        let at = self.created_at.trim();
        if at.is_empty() {
            "未命名快照".to_string()
        } else {
            format!("快照 {at}")
        }
    }

    pub fn scope_label(&self) -> String {
        let scope = self.scope.trim();
        if scope.is_empty() {
            "全部".to_string()
        } else {
            scope.to_string()
        }
    }
}

/// 一次「应用/恢复/建快照」前的现场备份（`backups/backup_<时间戳>_<kind>.json`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupFile {
    pub version: u32,
    /// `apply` / `restore` / `snapshot`。
    pub kind: String,
    pub created_at: String,
    #[serde(default)]
    pub created_unix: u64,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub entries: BTreeMap<String, SnapshotItem>,
}

impl BackupFile {
    pub fn new(kind: &str, note: &str, entries: BTreeMap<String, SnapshotItem>) -> Self {
        Self {
            version: SNAPSHOT_VERSION,
            kind: kind.to_string(),
            created_at: crate::storage::now_local_string(),
            created_unix: crate::storage::unix_now(),
            note: note.to_string(),
            entries,
        }
    }
}

/// 「打开方式」候选程序。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppCandidate {
    pub name: String,
    /// 可写入关联的可执行文件；`None` 表示只能展示、不能直接应用。
    pub exe: Option<String>,
    pub prog_id: Option<String>,
    /// 是否就是当前默认程序。
    pub current: bool,
}

impl AppCandidate {
    /// 界面展示的副标题：exe 路径或 ProgId。
    pub fn subtitle(&self) -> String {
        if let Some(exe) = &self.exe {
            exe.clone()
        } else if let Some(pid) = &self.prog_id {
            format!("ProgId：{pid}")
        } else {
            String::new()
        }
    }

    pub fn applyable(&self) -> bool {
        self.exe.is_some()
    }
}

/// 系统里已注册的扩展名 + 当前关联（用于「从系统导入」）。
#[derive(Debug, Clone)]
pub struct SystemExt {
    pub ext: String,
    pub assoc: AssocInfo,
}

impl SystemExt {
    pub fn display_name(&self) -> String {
        self.assoc.display_name()
    }
}

/// 行的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssocState {
    Synced,
    Changed,
    Locked,
    NotInSnapshot,
}

impl AssocState {
    pub fn label(self) -> &'static str {
        match self {
            AssocState::Synced => "已同步",
            AssocState::Changed => "已变更",
            AssocState::Locked => "已锁定",
            AssocState::NotInSnapshot => "未入快照",
        }
    }

    pub fn order(self) -> u8 {
        match self {
            AssocState::Locked => 0,
            AssocState::Changed => 1,
            AssocState::NotInSnapshot => 2,
            AssocState::Synced => 3,
        }
    }
}

/// 界面主列表的一行。
#[derive(Debug, Clone)]
pub struct Row {
    pub ext: String,
    pub category: String,
    pub current: AssocInfo,
    pub baseline: Option<SnapshotItem>,
    pub locked: bool,
    pub locked_reason: String,
    pub error: Option<String>,
}

impl Row {
    pub fn state(&self) -> AssocState {
        if self.locked {
            return AssocState::Locked;
        }
        match &self.baseline {
            None => AssocState::NotInSnapshot,
            Some(base) => {
                if same_target(&self.current, base) {
                    AssocState::Synced
                } else {
                    AssocState::Changed
                }
            }
        }
    }

    pub fn current_path(&self) -> Option<&str> {
        self.current.display_path()
    }

    pub fn baseline_name(&self) -> String {
        self.baseline
            .as_ref()
            .map(SnapshotItem::display_name)
            .unwrap_or_else(|| "未记录".to_string())
    }

    pub fn baseline_path(&self) -> Option<&str> {
        self.baseline.as_ref().and_then(SnapshotItem::display_path)
    }

    pub fn is_changed(&self) -> bool {
        self.state() == AssocState::Changed
    }
}

/// 判断当前关联是否与快照基准一致。
pub fn same_target(current: &AssocInfo, base: &SnapshotItem) -> bool {
    match (base.exe.as_deref(), current.exe.as_deref()) {
        (Some(a), Some(b)) => normalize_path(a) == normalize_path(b),
        (Some(_), None) => false,
        (None, _) => match (base.prog_id.as_deref(), current.prog_id.as_deref()) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            (None, None) => current.is_empty(),
            _ => false,
        },
    }
}

/// 一次批量操作的结果统计。
#[derive(Debug, Clone, Default)]
pub struct OpReport {
    pub succeeded: Vec<String>,
    pub skipped_locked: Vec<String>,
    pub failed: Vec<(String, String)>,
    /// 需要人工处理的项（例如快照中的程序已不存在）。
    pub manual: Vec<(String, String)>,
}

impl OpReport {
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.succeeded.is_empty() {
            parts.push(format!("成功 {} 项", self.succeeded.len()));
        }
        if !self.skipped_locked.is_empty() {
            parts.push(format!("跳过已锁定 {} 项", self.skipped_locked.len()));
        }
        if !self.failed.is_empty() {
            parts.push(format!("失败 {} 项", self.failed.len()));
        }
        if !self.manual.is_empty() {
            parts.push(format!("需手动处理 {} 项", self.manual.len()));
        }
        if parts.is_empty() {
            "没有需要处理的项".to_string()
        } else {
            parts.join("，")
        }
    }

    pub fn details(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (ext, err) in &self.failed {
            out.push(format!("{} 失败：{}", ext, err));
        }
        for (ext, err) in &self.manual {
            out.push(format!("{} 需手动处理：{}", ext, err));
        }
        out
    }
}

// ---------------------------------------------------------------------------
// 工具函数
// ---------------------------------------------------------------------------

/// 统一扩展名格式：小写并带前导点。
pub fn normalize_ext(raw: &str) -> String {
    let mut s = raw.trim().to_lowercase();
    if s.is_empty() {
        return String::new();
    }
    if !s.starts_with('.') {
        s.insert(0, '.');
    }
    s
}

/// 扩展名合法性：点后 1~32 个字母/数字/下划线/连字符，允许 `.tar.gz` 形式不再细分。
pub fn is_valid_ext(ext: &str) -> bool {
    let body = ext.strip_prefix('.').unwrap_or(ext);
    !body.is_empty()
        && body.len() <= 32
        && body.chars().all(|c| {
            c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '+' || c == '#' || c == '.'
        })
}

/// 路径比较用的归一化：小写、去引号、统一反斜杠。
pub fn normalize_path(path: &str) -> String {
    let mut s = path.trim().trim_matches('"').replace('/', "\\");
    while s.contains("\\\\") {
        s = s.replace("\\\\", "\\");
    }
    s.to_lowercase()
}

/// 取可执行文件名（不含目录与扩展名）。
pub fn file_stem_of(path: &str) -> Option<String> {
    let p = std::path::Path::new(path);
    p.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
}

fn default_categories() -> Vec<Category> {
    [
        ("text_config", "文本与配置"),
        ("code_script", "代码与脚本"),
        ("image", "图片"),
        ("video", "视频"),
        ("audio", "音频"),
        ("office_doc", "文档与表格"),
        ("archive", "压缩包"),
        ("custom", "自定义"),
    ]
    .into_iter()
    .map(|(id, name)| Category {
        id: id.to_string(),
        name: name.to_string(),
    })
    .collect()
}

fn build_default_config() -> Config {
    let groups: &[(&str, &[&str])] = &[
        (
            "text_config",
            &[
                ".txt",
                ".log",
                ".conf",
                ".cfg",
                ".ini",
                ".env",
                ".toml",
                ".yml",
                ".yaml",
                ".json",
                ".xml",
                ".properties",
            ],
        ),
        (
            "code_script",
            &[
                ".sql", ".sh", ".bat", ".cmd", ".ps1", ".py", ".js", ".ts", ".go", ".rs", ".java",
                ".c", ".cpp", ".h", ".html", ".css", ".md",
            ],
        ),
        (
            "image",
            &[
                ".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".ico", ".svg", ".tiff", ".tif",
            ],
        ),
        (
            "video",
            &[
                ".mp4", ".mkv", ".avi", ".mov", ".wmv", ".flv", ".webm", ".m4v", ".ts",
            ],
        ),
        (
            "audio",
            &[".mp3", ".flac", ".wav", ".aac", ".ogg", ".m4a", ".wma"],
        ),
        (
            "office_doc",
            &[
                ".csv", ".tsv", ".pdf", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx",
            ],
        ),
        (
            "archive",
            &[".zip", ".7z", ".rar", ".tar", ".gz", ".bz2", ".xz", ".zst"],
        ),
        ("custom", &[]),
    ];

    let mut entries = Vec::new();
    for (cat, exts) in groups {
        for ext in *exts {
            let ext = normalize_ext(ext);
            if entries.iter().any(|e: &ExtEntry| e.ext == ext) {
                // `.ts` 同时出现在“代码与脚本”和“视频”里，保留首次归属。
                continue;
            }
            entries.push(ExtEntry {
                ext,
                category: cat.to_string(),
            });
        }
    }

    Config {
        version: CONFIG_VERSION,
        categories: default_categories(),
        entries,
        programs: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_has_no_duplicate_ext() {
        let cfg = build_default_config();
        let mut seen = std::collections::HashSet::new();
        for e in &cfg.entries {
            assert!(seen.insert(e.ext.clone()), "重复扩展名 {}", e.ext);
        }
        assert!(cfg.entries.iter().any(|e| e.ext == ".txt"));
        assert!(cfg.entries.iter().all(|e| e.ext.starts_with('.')));
    }

    #[test]
    fn ext_normalization() {
        assert_eq!(normalize_ext("TXT"), ".txt");
        assert_eq!(normalize_ext(" .Yml "), ".yml");
        assert!(is_valid_ext(".tar.gz"));
        assert!(!is_valid_ext("."));
        assert!(!is_valid_ext(".a b"));
    }

    #[test]
    fn state_comparison() {
        let base = SnapshotItem {
            exe: Some(r"C:\Tools\Notepad.exe".into()),
            prog_id: Some("Notepad".into()),
            ..Default::default()
        };
        let same = AssocInfo {
            exe: Some(r"c:/tools/NOTEPAD.EXE".into()),
            prog_id: Some("Notepad".into()),
            ..Default::default()
        };
        assert!(same_target(&same, &base));
        let other = AssocInfo {
            exe: Some(r"C:\Other\app.exe".into()),
            ..Default::default()
        };
        assert!(!same_target(&other, &base));
        assert!(same_target(&AssocInfo::default(), &SnapshotItem::default()));
    }

    #[test]
    fn add_and_remove_ext() {
        let mut cfg = build_default_config();
        assert!(cfg.add_ext(".myext", "custom").unwrap());
        assert!(cfg.add_ext("MYEXT", "custom").is_err());
        cfg.set_ext_category(".myext", "image");
        assert_eq!(
            cfg.category_name(
                &cfg.entries
                    .iter()
                    .find(|e| e.ext == ".myext")
                    .unwrap()
                    .category
            ),
            "图片"
        );
        cfg.remove_ext(".myext");
        assert!(!cfg.has_ext(".myext"));
    }
}
