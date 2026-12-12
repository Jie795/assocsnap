//! 图形界面：主列表、批量设置、一键恢复、快照管理、系统导入、打开方式选择器。

use crate::model::{AppCandidate, AssocState, Config, OpReport, Row, Snapshot, SystemExt};
use crate::registry_ops;
use crate::scanner;
use crate::storage::Store;

use eframe::egui;
use egui::{Align, Color32, CornerRadius, Layout, Margin, RichText, Stroke};

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// 布局常量
// ---------------------------------------------------------------------------

const ROW_H: f32 = 32.0;
/// 所有按钮（工具栏、对话框、表格行内）统一最小高度。
const BTN_H: f32 = 26.0;
const COL_CHECK: f32 = 28.0;
const COL_EXT: f32 = 92.0;
const COL_CAT: f32 = 108.0;
const COL_STATE: f32 = 86.0;
const COL_CURRENT: f32 = 220.0;
const COL_SNAP: f32 = 180.0;
const COL_ACTION: f32 = 196.0;
/// 纵向滚动条占位：列宽先扣掉这部分，避免最右一列被滚动条压住。
const SCROLLBAR_ALLOWANCE: f32 = 14.0;

const C_OK: Color32 = Color32::from_rgb(0x2E, 0x9E, 0x5B);
const C_WARN: Color32 = Color32::from_rgb(0xC0, 0x7A, 0x0B);
const C_ERR: Color32 = Color32::from_rgb(0xC0, 0x39, 0x39);
const C_MUTED: Color32 = Color32::from_gray(0x88);
const C_CAT_BG: Color32 = Color32::from_gray(0xEE);
const C_STRIPE: Color32 = Color32::from_gray(0xF7);
const C_HOVER: Color32 = Color32::from_rgb(0xEF, 0xF3, 0xF9);
const C_SELECTED: Color32 = Color32::from_rgb(0xE8, 0xF1, 0xFC);
const C_HEADER_BG: Color32 = Color32::from_gray(0xF1);
const C_LINE: Color32 = Color32::from_gray(0xE6);
/// 主按钮（“打开方式…”）的强调底色与描边。
const C_PRIMARY_BG: Color32 = Color32::from_rgb(0xEA, 0xF2, 0xFF);
const C_PRIMARY_TEXT: Color32 = Color32::from_rgb(0x1F, 0x4E, 0x9C);

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

/// 窗口与任务栏图标：64×64 原始 RGBA，由 `scripts/make_icon.py` 生成。
fn window_icon() -> egui::IconData {
    egui::IconData {
        rgba: include_bytes!("../assets/app-icon-64.rgba").to_vec(),
        width: 64,
        height: 64,
    }
}

/// 启动图形界面（失败时把原因写到临时日志，release 下没有控制台）。
pub fn run() {
    let store = Store::discover();
    let (config, mut notes) = store.load_config();
    let (snapshot, snap_notes) = store.load_snapshot();
    notes.extend(snap_notes);
    if let Some(note) = &store.note {
        notes.push(note.clone());
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("AssocSnap · 默认打开方式快照管理")
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([960.0, 620.0])
            .with_icon(window_icon()),
        centered: true,
        ..Default::default()
    };

    let result = eframe::run_native(
        "AssocSnap",
        options,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx);
            configure_style(&cc.egui_ctx);
            let mut app = AssocSnapApp::new(store, config, snapshot, notes);
            app.pending_startup_scan = true;
            Ok(Box::new(app))
        }),
    );

    if let Err(err) = result {
        let path = std::env::temp_dir().join("assocsnap-ui-error.log");
        let text = format!(
            "[{}] GUI 启动失败：{err}\n",
            crate::storage::now_local_string()
        );
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut f| {
                use std::io::Write;
                f.write_all(text.as_bytes())
            });
        eprintln!("GUI 启动失败：{err}");
    }
}

/// 安装中文字体：优先黑体，其次雅黑、宋体；找不到时保持内置字体。
fn install_fonts(ctx: &egui::Context) {
    const CANDIDATES: [&str; 3] = [
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\simsun.ttc",
    ];
    for path in CANDIDATES {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert(
            "cjk".to_owned(),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, "cjk".to_owned());
        }
        ctx.set_fonts(fonts);
        return;
    }
}

fn configure_style(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Light);
    let mut style = (*ctx.style_of(egui::Theme::Light)).clone();
    style.visuals = egui::Visuals::light();
    style.visuals.window_corner_radius = CornerRadius::same(10);
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 4.0);
    style.spacing.interact_size.y = 24.0;
    // 允许在任意标签上拖选文字（Ctrl+C 可复制），默认开，这里显式声明防止主题覆盖。
    style.interaction.selectable_labels = true;
    if let Some(body) = style.text_styles.get_mut(&egui::TextStyle::Body) {
        body.size = 13.5;
    }
    if let Some(small) = style.text_styles.get_mut(&egui::TextStyle::Small) {
        small.size = 12.0;
    }
    if let Some(button) = style.text_styles.get_mut(&egui::TextStyle::Button) {
        button.size = 13.0;
    }

    // 选中行文字保持深色，避免浅蓝底上出现蓝字。
    style.visuals.selection.stroke = egui::Stroke::new(1.0, Color32::from_gray(0x33));

    // 表格外观（egui_extras::TableBuilder 使用 visuals.table 绘制表头/斑马纹/选中态）。
    style.visuals.table.header_fill = C_HEADER_BG;
    style.visuals.table.stripe_fill = Some(C_STRIPE);
    style.visuals.table.selected_row_fill = Some(C_SELECTED);
    style.visuals.table.hovered_row_fill = Some(C_HOVER);
    style.visuals.table.cell_margin = Margin::symmetric(5, 2);
    style.visuals.table.header_stroke = egui::Stroke::new(1.0, C_LINE);
    style.visuals.table.row_stroke = egui::Stroke::NONE;
    style.visuals.table.column_stroke = egui::Stroke::NONE;
    style.visuals.table.outer_stroke = egui::Stroke::NONE;
    style.visuals.table.corner_radius = CornerRadius::same(4);

    ctx.set_style_of(egui::Theme::Light, style);
}

// ---------------------------------------------------------------------------
// 后台任务
// ---------------------------------------------------------------------------

enum JobMsg {
    Progress(usize, usize),
    ScanDone(Vec<Row>),
    Applied(OpReport),
    Restored(scanner::RestoreResult),
    /// 系统已注册扩展名枚举完成。
    SystemExtsDone(Vec<SystemExt>),
    /// 某个扩展名的候选打开程序读取完成。
    OpenersDone(String, Vec<AppCandidate>),
    /// 强制恢复单个已锁定项的结果。
    ForceDone(String, Result<(), String>),
}

struct Job {
    rx: Receiver<JobMsg>,
    label: String,
    progress: Option<(usize, usize)>,
    id: u64,
}

/// 任务序号：用于区分「旧任务的通道断开」与「当前任务本身异常退出」。
static NEXT_JOB_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_job_id() -> u64 {
    NEXT_JOB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Selected,
    Filtered,
    /// 当前筛选的分类。
    Category,
}

/// 快照目标：`None` 表示当前基准快照，`Some(id)` 表示 `snapshots/<id>.json` 这个历史快照。
#[derive(Clone, PartialEq, Eq)]
struct SnapshotTarget {
    id: Option<String>,
    name: String,
    entries: BTreeMap<String, crate::model::SnapshotItem>,
}

impl SnapshotTarget {
    fn active(snapshot: &Snapshot) -> Self {
        Self {
            id: None,
            name: format!("当前基准 · {}", snapshot.display_name()),
            entries: snapshot.entries.clone(),
        }
    }

    fn from_snapshot(snapshot: &Snapshot) -> Self {
        Self {
            id: Some(snapshot.id.clone()),
            name: snapshot.display_name(),
            entries: snapshot.entries.clone(),
        }
    }

    fn contains(&self, ext: &str) -> bool {
        self.entries.contains_key(ext)
    }
}

struct RestoreDialog {
    targets: Vec<SnapshotTarget>,
    target_index: usize,
    selected: Vec<String>,
    filtered: Vec<String>,
    category: Vec<String>,
    category_label: String,
    scope: Scope,
}

struct CreateSnapshotDialog {
    name: String,
    note: String,
    selected: Vec<String>,
    filtered: Vec<String>,
    category: Vec<String>,
    category_label: String,
    scope: Scope,
}

struct ImportDialog {
    items: Vec<SystemExt>,
    managed: HashSet<String>,
    checked: HashSet<String>,
    query: String,
    category: String,
    loading: bool,
    error: Option<String>,
}

struct ApplyDialog {
    selected: Vec<String>,
    filtered: Vec<String>,
    category: Vec<String>,
    category_label: String,
    scope: Scope,
    program: String,
    error: Option<String>,
}

struct OpenWithDialog {
    ext: String,
    candidates: Vec<AppCandidate>,
    query: String,
    picked: Option<usize>,
    loading: bool,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastKind {
    Ok,
    Warn,
    Error,
}

impl ToastKind {
    fn fill(self) -> Color32 {
        match self {
            ToastKind::Ok => Color32::from_rgb(0x2E, 0x7D, 0x4F),
            ToastKind::Warn => Color32::from_rgb(0x9A, 0x62, 0x0B),
            ToastKind::Error => Color32::from_rgb(0xA3, 0x2B, 0x2B),
        }
    }
}

struct Toast {
    text: String,
    kind: ToastKind,
    at: Instant,
}

// ---------------------------------------------------------------------------
// 应用状态
// ---------------------------------------------------------------------------

struct AssocSnapApp {
    store: Store,
    config: Config,
    snapshot: Snapshot,
    snapshots: Vec<Snapshot>,
    rows: Vec<Row>,
    selected: HashSet<String>,
    anchor: Option<usize>,
    query: String,
    category: Option<String>,
    only_changed: bool,
    only_locked: bool,
    sort_by_state: bool,
    job: Option<Job>,
    status: String,
    notes: Vec<String>,
    toast: Option<Toast>,
    apply_dialog: Option<ApplyDialog>,
    restore_dialog: Option<RestoreDialog>,
    /// 待确认的“强制恢复”扩展名。
    force_confirm: Option<String>,
    create_snapshot_dialog: Option<CreateSnapshotDialog>,
    import_dialog: Option<ImportDialog>,
    open_with_dialog: Option<OpenWithDialog>,
    show_help: bool,
    show_snapshots: bool,
    new_ext: String,
    new_category: String,
    pending_startup_scan: bool,
}

/// 表格行视图：进入表格闭包前先把要展示的数据全部算好。
/// 表格的 header/body 闭包都只读这些数据、把动作记到本地变量，
/// 真正的注册表与配置修改放在表格构建完成之后执行。
struct RowView {
    ext: String,
    category_id: String,
    category_name: String,
    state_label: String,
    state_color: Color32,
    state_hover: Option<String>,
    current_name: String,
    current_hover: Option<String>,
    current_empty: bool,
    baseline_name: String,
    baseline_hover: Option<String>,
    baseline_recorded: bool,
    can_restore: bool,
    locked: bool,
    /// 已锁定但快照里有基线，可以走“强制”路径。
    can_force: bool,
    detail: String,
}

enum RowAction {
    Restore(String),
    /// 强制恢复「已锁定」项（删除并重建 UserChoice）。
    Force(String),
    OpenWith(String),
    Remove(String),
}

impl AssocSnapApp {
    fn new(store: Store, config: Config, snapshot: Snapshot, notes: Vec<String>) -> Self {
        let status = format!("就绪 · 共 {} 个受管扩展名", config.entries.len());
        let snapshots = store.list_snapshots();
        Self {
            store,
            config,
            snapshot,
            snapshots,
            rows: Vec::new(),
            selected: HashSet::new(),
            anchor: None,
            query: String::new(),
            category: None,
            only_changed: false,
            only_locked: false,
            sort_by_state: false,
            job: None,
            status,
            notes,
            toast: None,
            apply_dialog: None,
            restore_dialog: None,
            force_confirm: None,
            create_snapshot_dialog: None,
            import_dialog: None,
            open_with_dialog: None,
            show_help: false,
            show_snapshots: false,
            new_ext: String::new(),
            new_category: "custom".to_string(),
            pending_startup_scan: false,
        }
    }

    // -- 提示 ---------------------------------------------------------------

    fn toast_ok(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            kind: ToastKind::Ok,
            at: Instant::now(),
        });
    }

    fn toast_warn(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            kind: ToastKind::Warn,
            at: Instant::now(),
        });
    }

    fn toast_err(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            kind: ToastKind::Error,
            at: Instant::now(),
        });
    }

    // -- 后台任务轮询 -------------------------------------------------------

    fn poll(&mut self) {
        // 记住本轮轮询的是哪一个任务：handler 里可能启动后续任务（例如恢复完成后
        // 自动重扫），此时旧通道的 disconnected 不能算到新任务头上。
        let Some(polled_id) = self.job.as_ref().map(|job| job.id) else {
            return;
        };
        let mut messages = Vec::new();
        let mut disconnected = false;
        if let Some(job) = &self.job {
            loop {
                match job.rx.try_recv() {
                    Ok(message) => messages.push(message),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        for message in messages {
            self.handle(message);
        }
        if disconnected && self.job.as_ref().map(|job| job.id) == Some(polled_id) {
            self.job = None;
            self.toast_err("后台任务异常退出（可能是权限或系统弹窗被拦截）");
        }
    }

    fn handle(&mut self, message: JobMsg) {
        match message {
            JobMsg::Progress(done, total) => {
                if let Some(job) = &mut self.job {
                    job.progress = Some((done, total));
                }
            }
            JobMsg::ScanDone(rows) => {
                self.job = None;
                self.rows = rows;
                if self.ensure_initial_snapshot() {
                    // 刚刚生成基准快照：把状态就地同步，避免列表仍显示“未入快照”。
                    for row in &mut self.rows {
                        row.baseline = self.snapshot.entries.get(&row.ext).cloned();
                    }
                }
                self.selected
                    .retain(|ext| self.rows.iter().any(|row| &row.ext == ext));
                self.anchor = None;
                let locked = self.rows.iter().filter(|row| row.locked).count();
                let changed = self.rows.iter().filter(|row| row.is_changed()).count();
                self.status = format!(
                    "扫描完成：{} 项 · 已锁定 {} 项 · 已变更 {} 项",
                    self.rows.len(),
                    locked,
                    changed
                );
            }
            JobMsg::Applied(report) => {
                self.job = None;
                let summary = report.summary();
                let details = report.details();
                self.status = format!("批量设置完成：{summary}");
                if report.failed.is_empty() && report.manual.is_empty() {
                    self.toast_ok(format!("批量设置完成：{summary}"));
                } else {
                    self.toast_warn(compose_details(&summary, &details));
                }
                self.start_scan();
            }
            JobMsg::Restored(result) => {
                self.job = None;
                let summary = result.report.summary();
                let details = result.report.details();
                let backup = match &result.backup {
                    Ok(path) => format!("回滚备份：{path}"),
                    Err(err) => format!("回滚备份失败：{err}"),
                };
                self.status = format!("恢复完成：{summary} · {backup}");
                if result.report.failed.is_empty() && result.report.manual.is_empty() {
                    self.toast_ok(format!("恢复完成：{summary}"));
                } else {
                    self.toast_warn(compose_details(&summary, &details));
                }
                self.start_scan();
            }
            JobMsg::SystemExtsDone(items) => {
                self.job = None;
                let total = items.len();
                if let Some(dialog) = &mut self.import_dialog {
                    dialog.items = items;
                    // 默认只勾选“已能解析到具体程序”的新扩展名，避免一次导入上千个无关项。
                    dialog.checked = dialog
                        .items
                        .iter()
                        .filter(|item| !dialog.managed.contains(&item.ext))
                        .filter(|item| {
                            item.assoc
                                .exe
                                .as_deref()
                                .map(|exe| !exe.trim().is_empty())
                                .unwrap_or(false)
                        })
                        .map(|item| item.ext.clone())
                        .collect();
                    dialog.loading = false;
                }
                self.status = format!("读取到 {total} 个系统扩展名，请选择要导入的项");
            }
            JobMsg::OpenersDone(ext, candidates) => {
                self.job = None;
                let count = candidates.len();
                if let Some(dialog) = &mut self.open_with_dialog {
                    dialog.picked = if count > 0 { Some(0) } else { None };
                    dialog.candidates = candidates;
                    dialog.loading = false;
                }
                self.status = format!("{ext}：找到 {count} 个候选打开程序");
            }
            JobMsg::ForceDone(ext, result) => {
                self.job = None;
                match result {
                    Ok(()) => {
                        self.status = format!("{ext}：已强制写入并回读通过");
                        self.toast_ok(format!("{ext}：强制写入成功"));
                    }
                    Err(err) => {
                        self.status = format!("{ext}：强制写入失败：{err}");
                        self.toast_err(format!("{ext}：强制写入失败：{err}"));
                    }
                }
                self.start_scan();
            }
        }
    }

    /// 首次启动：还没有任何快照时，以当前关联生成初始基准。返回是否新生成了快照。
    fn ensure_initial_snapshot(&mut self) -> bool {
        if self.store.snapshot_path().exists() || !self.snapshot.is_empty() {
            return false;
        }
        let mut snapshot =
            scanner::snapshot_from_rows(&self.rows, None).with_meta("初始基准快照", "", "全部");
        if snapshot.is_empty() {
            return false;
        }
        match self.store.save_snapshot(&mut snapshot) {
            Ok(_) => {
                self.toast_ok("首次启动：已生成基准快照");
                self.status = "首次启动：已按当前关联生成基准快照".to_string();
                self.reload_snapshots();
                self.snapshot = snapshot;
                true
            }
            Err(err) => {
                self.toast_err(format!("生成初始快照失败：{err}"));
                false
            }
        }
    }

    fn reload_snapshots(&mut self) {
        self.snapshots = self.store.list_snapshots();
    }

    fn save_config_quiet(&mut self) {
        if let Err(err) = self.store.save_config(&self.config) {
            self.toast_err(format!("保存 config.json 失败：{err}"));
        }
    }

    fn start_scan(&mut self) {
        if self.job.is_some() {
            self.toast_warn("已有任务在执行，请稍候");
            return;
        }
        self.status = "正在扫描当前默认打开方式…".to_string();
        let (tx, rx) = mpsc::channel();
        let config = self.config.clone();
        let snapshot = self.snapshot.clone();
        std::thread::spawn(move || {
            registry_ops::refresh_locks();
            let rows = scanner::scan_rows(&config, Some(&snapshot));
            let _ = tx.send(JobMsg::ScanDone(rows));
        });
        self.job = Some(Job {
            rx,
            label: "扫描关联".to_string(),
            progress: None,
            id: next_job_id(),
        });
    }

    fn start_apply(&mut self, exts: Vec<String>, program: String) -> bool {
        if self.job.is_some() {
            self.toast_warn("已有任务在执行，请稍候");
            return false;
        }
        if exts.is_empty() {
            self.toast_err("没有可应用的扩展名");
            return false;
        }
        let target = PathBuf::from(program.trim());
        if !target.is_file() {
            self.toast_err(format!("目标程序不存在：{}", target.display()));
            return false;
        }
        let name = target
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_default();
        self.config
            .remember_program(&target.display().to_string(), &name);
        self.save_config_quiet();

        let (tx, rx) = mpsc::channel();
        let worker_exts = exts.clone();
        let worker_target = target.clone();
        let store = self.store.clone();
        std::thread::spawn(move || {
            let report =
                scanner::apply_batch(&store, &worker_exts, &worker_target, &mut |done, total| {
                    let _ = tx.send(JobMsg::Progress(done, total));
                });
            let _ = tx.send(JobMsg::Applied(report));
        });

        self.status = format!("正在批量设置 {} 项 → {}", exts.len(), target.display());
        self.job = Some(Job {
            rx,
            label: format!("批量设置（{} 项）", exts.len()),
            progress: Some((0, exts.len())),
            id: next_job_id(),
        });
        true
    }

    fn start_restore(&mut self, exts: Vec<String>, target: SnapshotTarget) -> bool {
        if self.job.is_some() {
            self.toast_warn("已有任务在执行，请稍候");
            return false;
        }
        if exts.is_empty() {
            self.toast_err("没有可恢复的项");
            return false;
        }
        if target.entries.is_empty() {
            self.toast_err("所选快照没有记录，无法恢复");
            return false;
        }
        let snapshot = Snapshot {
            version: crate::model::SNAPSHOT_VERSION,
            id: target
                .id
                .clone()
                .unwrap_or_else(|| self.snapshot.id.clone()),
            name: target.name.clone(),
            note: String::new(),
            scope: String::new(),
            created_at: self.snapshot.created_at.clone(),
            created_unix: self.snapshot.created_unix,
            entries: target.entries,
        };
        let (tx, rx) = mpsc::channel();
        let store = self.store.clone();
        let worker_exts = exts.clone();
        std::thread::spawn(move || {
            let result = scanner::restore(&store, &snapshot, &worker_exts, &mut |done, total| {
                let _ = tx.send(JobMsg::Progress(done, total));
            });
            let _ = tx.send(JobMsg::Restored(result));
        });

        self.status = format!("正在按「{}」恢复 {} 项…", target.name, exts.len());
        self.job = Some(Job {
            rx,
            label: format!("一键恢复（{} 项）", exts.len()),
            progress: Some((0, exts.len())),
            id: next_job_id(),
        });
        true
    }

    /// 强制恢复一个受 UCPD 保护的扩展名（删除并重建 UserChoice）。
    fn start_force(&mut self, ext: String) {
        if self.job.is_some() {
            self.toast_warn("已有任务在执行，请稍候");
            return;
        }
        let Some(item) = self.snapshot.entries.get(&ext).cloned() else {
            self.toast_err(format!("{ext}：当前快照里没有记录，无法强制恢复"));
            return;
        };
        let (tx, rx) = mpsc::channel();
        let worker_ext = ext.clone();
        std::thread::spawn(move || {
            let result =
                scanner::force_restore_item(&worker_ext, &item).map_err(|err| err.message());
            let _ = tx.send(JobMsg::ForceDone(worker_ext, result));
        });
        self.status = format!("{ext}：正在强制写入（删除并重建 UserChoice）…");
        self.job = Some(Job {
            rx,
            label: format!("强制写入（{ext}）"),
            progress: Some((0, 1)),
            id: next_job_id(),
        });
    }

    /// 打开应用内“打开方式”选择器，并在后台读取候选程序。
    fn open_open_with_dialog(&mut self, ext: String) {
        self.open_with_dialog = Some(OpenWithDialog {
            ext: ext.clone(),
            candidates: Vec::new(),
            query: String::new(),
            picked: None,
            loading: true,
            error: None,
        });
        if self.job.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let worker = ext.clone();
        std::thread::spawn(move || {
            let list = registry_ops::openers_for(&worker);
            let _ = tx.send(JobMsg::OpenersDone(worker, list));
        });
        self.job = Some(Job {
            rx,
            label: format!("读取 {ext} 的候选程序…"),
            progress: None,
            id: next_job_id(),
        });
    }

    /// 把选中的程序写入某个扩展名的默认关联。
    fn apply_single(&mut self, ext: &str, candidate: &AppCandidate) {
        let Some(exe) = candidate.exe.clone() else {
            self.toast_err("该候选项没有可执行文件路径，无法设置");
            return;
        };
        let path = PathBuf::from(&exe);
        if !path.is_file() {
            self.toast_err(format!("程序不存在：{exe}"));
            return;
        }
        match registry_ops::apply_assoc(ext, &path) {
            Ok(info) => {
                let name = info.display_name();
                self.config.remember_program(&exe, &name);
                self.save_config_quiet();
                self.status = format!("{ext} 的默认打开方式已设置为「{name}」");
                self.toast_ok(format!("{ext} 的默认打开方式已设置为「{name}」"));
                self.start_scan();
            }
            Err(err) => {
                self.status = format!("设置 {ext} 失败：{}", err.message());
                self.toast_err(format!("设置 {ext} 失败：{}", err.message()));
            }
        }
    }

    /// 在后台读取系统已注册的扩展名。
    fn start_import_system_exts(&mut self) {
        if self.job.is_some() {
            self.toast_warn("已有任务在执行，请稍候");
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let items = registry_ops::system_extensions();
            let _ = tx.send(JobMsg::SystemExtsDone(items));
        });
        self.status = "正在读取系统已注册的扩展名…".to_string();
        self.job = Some(Job {
            rx,
            label: "读取系统扩展名…".to_string(),
            progress: None,
            id: next_job_id(),
        });
    }

    // -- 过滤 ---------------------------------------------------------------

    fn filtered_indices(&self) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                if self.only_changed && !row.is_changed() {
                    return false;
                }
                if self.only_locked && !row.locked {
                    return false;
                }
                if let Some(category) = &self.category {
                    if &row.category != category {
                        return false;
                    }
                }
                if query.is_empty() {
                    return true;
                }
                if row.ext.to_lowercase().contains(&query) {
                    return true;
                }
                if self
                    .config
                    .category_name(&row.category)
                    .to_lowercase()
                    .contains(&query)
                {
                    return true;
                }
                if let Some(name) = &row.current.app_name {
                    if name.to_lowercase().contains(&query) {
                        return true;
                    }
                }
                if let Some(prog_id) = &row.current.prog_id {
                    if prog_id.to_lowercase().contains(&query) {
                        return true;
                    }
                }
                if let Some(path) = row.current_path() {
                    if path.to_lowercase().contains(&query) {
                        return true;
                    }
                }
                if let Some(name) = row.baseline.as_ref().map(|base| base.display_name()) {
                    if name.to_lowercase().contains(&query) {
                        return true;
                    }
                }
                false
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// 当前作用域内的扩展名：选中项，或当前筛选结果。
    fn scope_exts(&self, selected_only: bool) -> Vec<String> {
        if selected_only {
            let mut exts: Vec<String> = self.selected.iter().cloned().collect();
            exts.sort();
            exts
        } else {
            self.filtered_indices()
                .into_iter()
                .map(|index| self.rows[index].ext.clone())
                .collect()
        }
    }

    // -- 面板 ---------------------------------------------------------------

    fn top_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("assocsnap_top")
            .frame(
                egui::Frame::NONE
                    .fill(Color32::from_gray(0xFB))
                    .inner_margin(Margin::symmetric(14, 10)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("AssocSnap").size(20.0).strong());
                    ui.label(
                        RichText::new("Windows 默认打开方式快照管理")
                            .small()
                            .color(C_MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(tool_button("说明")).clicked() {
                            self.show_help = true;
                        }
                        if ui.add(tool_button("数据目录")).clicked() {
                            open_data_dir(&self.store);
                        }
                        let busy = self.job.is_some();
                        if ui.add_enabled(!busy, tool_button("刷新")).clicked() {
                            self.start_scan();
                        }
                        if let Some(job) = &self.job {
                            ui.add(egui::Spinner::new().size(14.0));
                            ui.label(RichText::new(&job.label).small().color(C_MUTED));
                        }
                    });
                });
                ui.add_space(6.0);
                self.filter_bar(ui);
                ui.add_space(4.0);
                self.action_bar(ui);
            });
    }

    fn filter_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("搜索").small().color(C_MUTED));
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .desired_width(238.0)
                    .hint_text("扩展名 / 程序 / ProgId / 分类"),
            );
            if response.changed() {
                self.anchor = None;
            }

            ui.separator();
            ui.label(RichText::new("分类").small().color(C_MUTED));
            let selected_text = self
                .category
                .as_ref()
                .map(|id| self.config.category_name(id))
                .unwrap_or_else(|| "全部".to_string());
            egui::ComboBox::from_id_salt("category_combo")
                .selected_text(selected_text)
                .width(136.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.category.is_none(), "全部")
                        .clicked()
                    {
                        self.category = None;
                        self.anchor = None;
                    }
                    let categories: Vec<(String, String)> = self
                        .config
                        .categories
                        .iter()
                        .map(|category| (category.id.clone(), category.name.clone()))
                        .collect();
                    for (id, name) in categories {
                        let count = self.rows.iter().filter(|row| row.category == id).count();
                        if ui
                            .selectable_label(
                                self.category.as_deref() == Some(id.as_str()),
                                format!("{name}（{count}）"),
                            )
                            .clicked()
                        {
                            self.category = Some(id);
                            self.anchor = None;
                        }
                    }
                });

            ui.separator();
            ui.checkbox(&mut self.only_changed, "仅看已变更");
            ui.checkbox(&mut self.only_locked, "仅看已锁定");
            ui.checkbox(&mut self.sort_by_state, "按状态排序");

            ui.separator();
            let shown = self.filtered_indices().len();
            ui.label(
                RichText::new(format!(
                    "显示 {shown} / 共 {} · 已选 {}",
                    self.rows.len(),
                    self.selected.len()
                ))
                .small()
                .color(C_MUTED),
            );
        });
    }

    fn action_bar(&mut self, ui: &mut egui::Ui) {
        let busy = self.job.is_some();
        let current = SnapshotTarget::active(&self.snapshot);
        let selected_targets: Vec<String> = filter_in_target(&self.scope_exts(true), &current);
        let filtered_targets: Vec<String> = filter_in_target(&self.scope_exts(false), &current);
        let can_restore = !selected_targets.is_empty() || !filtered_targets.is_empty();

        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!busy && can_restore, tool_button("一键恢复快照…"))
                .on_hover_text("按所选快照批量还原默认打开方式（锁定项自动跳过，恢复前生成时间戳回滚备份）")
                .clicked()
            {
                self.open_restore_dialog();
            }

            if ui
                .add_enabled(!busy, tool_button("批量应用到已勾选项…"))
                .on_hover_text("把勾选（或当前筛选结果）统一设置为同一程序")
                .clicked()
            {
                self.open_apply_dialog();
            }

            if !self.selected.is_empty()
                && ui
                    .add(tool_button("复制所选"))
                    .on_hover_text("把勾选项的扩展名、分类、状态与程序复制到剪贴板（制表符分隔，可直接粘贴进表格）")
                    .clicked()
            {
                self.copy_selected(ui.ctx());
            }

            if ui
                .add_enabled(!busy, tool_button("新建快照…"))
                .on_hover_text("为当前关联创建一份命名快照；可只记录勾选项或当前分类")
                .clicked()
            {
                self.open_create_snapshot_dialog();
            }

            if ui
                .add(tool_button("快照管理…"))
                .on_hover_text("查看历史快照：切换基准、按指定快照恢复、删除")
                .clicked()
            {
                self.reload_snapshots();
                self.show_snapshots = true;
            }

            if ui
                .add(tool_button("从系统导入…"))
                .on_hover_text("列出系统已注册的扩展名，按关键词筛选后导入受管列表")
                .clicked()
            {
                self.open_import_dialog();
            }

            ui.separator();
            ui.label(RichText::new("添加扩展名").small().color(C_MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut self.new_ext)
                    .desired_width(104.0)
                    .hint_text(".abc"),
            );
            egui::ComboBox::from_id_salt("new_ext_category")
                .selected_text(self.config.category_name(&self.new_category))
                .width(124.0)
                .show_ui(ui, |ui| {
                    let categories: Vec<(String, String)> = self
                        .config
                        .categories
                        .iter()
                        .map(|category| (category.id.clone(), category.name.clone()))
                        .collect();
                    for (id, name) in categories {
                        ui.selectable_value(&mut self.new_category, id, name);
                    }
                });
            if ui
                .add_enabled(!busy, tool_button("添加"))
                .clicked()
            {
                self.add_new_ext();
            }
            ui.label(
                RichText::new("按回车也可添加")
                    .small()
                    .color(C_MUTED),
            );
        });
    }

    fn status_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("assocsnap_status")
            .frame(
                egui::Frame::NONE
                    .fill(Color32::from_gray(0xF4))
                    .inner_margin(Margin::symmetric(14, 7)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let locked = self.rows.iter().filter(|row| row.locked).count();
                    let changed = self.rows.iter().filter(|row| row.is_changed()).count();
                    let unseen = self
                        .rows
                        .iter()
                        .filter(|row| row.baseline.is_none())
                        .count();
                    ui.label(RichText::new(format!("共 {} 项", self.rows.len())).small());
                    ui.label(
                        RichText::new(format!(
                            "锁定 {locked} · 变更 {changed} · 未入快照 {unseen}"
                        ))
                        .small()
                        .color(C_MUTED),
                    );
                    ui.separator();
                    let status_response = ui.label(RichText::new(&self.status).small());
                    let status_copy = self.status.clone();
                    status_response.context_menu(|ui| {
                        if ui.button("复制状态文本").clicked() {
                            ui.ctx().copy_text(status_copy.clone());
                            ui.close();
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(job) = &self.job {
                            if let Some((done, total)) = job.progress {
                                let fraction = if total > 0 {
                                    done as f32 / total as f32
                                } else {
                                    0.0
                                };
                                ui.add(
                                    egui::ProgressBar::new(fraction)
                                        .desired_width(130.0)
                                        .text(format!("{done}/{total}")),
                                );
                            } else {
                                ui.add(egui::Spinner::new().size(12.0));
                            }
                        }
                        let snapshot_text = if self.snapshot.is_empty() {
                            "尚无快照".to_string()
                        } else if self.snapshot.name.trim().is_empty() {
                            format!("基准：{}", self.snapshot.created_at)
                        } else {
                            format!("基准：{}", self.snapshot.display_name())
                        };
                        let snapshot_detail = format!(
                            "{}\n创建时间：{}\n条目：{}",
                            snapshot_text,
                            self.snapshot.created_at,
                            self.snapshot.entries.len()
                        );
                        ui.label(RichText::new(snapshot_text).small().color(C_MUTED))
                            .on_hover_text(format!(
                                "创建时间：{}\n条目：{}",
                                self.snapshot.created_at,
                                self.snapshot.entries.len()
                            ))
                            .context_menu(|ui| {
                                if ui.button("复制基准信息").clicked() {
                                    ui.ctx().copy_text(snapshot_detail.clone());
                                    ui.close();
                                }
                            });
                        if ui.add(tool_button("打开数据目录")).clicked() {
                            open_data_dir(&self.store);
                        }
                    });
                });
            });
    }

    // -- 表格 ---------------------------------------------------------------

    fn table(&mut self, ui: &mut egui::Ui) {
        let mut indices = self.filtered_indices();
        if self.sort_by_state {
            indices.sort_by_key(|&index| (self.rows[index].state().order(), index));
        }

        if indices.is_empty() {
            ui.add_space(28.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("没有匹配的扩展名").color(C_MUTED).size(14.0));
            });
            return;
        }

        let total = indices.len();
        let busy = self.job.is_some();

        let categories: Vec<(String, String)> = self
            .config
            .categories
            .iter()
            .map(|category| (category.id.clone(), category.name.clone()))
            .collect();

        let views: Vec<RowView> = indices
            .iter()
            .map(|&index| {
                let row = &self.rows[index];
                let state = row.state();
                let (state_color, state_label) = if row.error.is_some() {
                    (C_ERR, "读取失败".to_string())
                } else {
                    let color = match state {
                        AssocState::Synced => C_OK,
                        AssocState::Changed => C_WARN,
                        AssocState::Locked => C_ERR,
                        AssocState::NotInSnapshot => C_MUTED,
                    };
                    (color, state.label().to_string())
                };
                let state_hover = if row.locked && !row.locked_reason.is_empty() {
                    Some(row.locked_reason.clone())
                } else {
                    row.error.clone()
                };

                let current_empty = row.current.is_empty();
                let current_name = if current_empty {
                    "无关联".to_string()
                } else {
                    row.current.display_name()
                };
                let mut current_hover = String::new();
                if let Some(path) = row.current_path() {
                    current_hover.push_str(&format!("当前程序：{path}\n"));
                }
                if let Some(prog_id) = &row.current.prog_id {
                    current_hover.push_str(&format!("当前 ProgId：{prog_id}\n"));
                }
                if let Some(command) = &row.current.command {
                    current_hover.push_str(&format!("命令：{command}\n"));
                }
                let current_hover =
                    (!current_hover.is_empty()).then(|| current_hover.trim_end().to_string());

                let baseline_recorded = row.baseline.is_some();
                let baseline_name = row.baseline_name();
                let mut baseline_hover = String::new();
                if let Some(path) = row.baseline_path() {
                    baseline_hover.push_str(&format!("快照程序：{path}\n"));
                }
                if let Some(prog_id) = row
                    .baseline
                    .as_ref()
                    .and_then(|base| base.prog_id.as_deref())
                {
                    baseline_hover.push_str(&format!("快照 ProgId：{prog_id}\n"));
                }
                let baseline_hover =
                    (!baseline_hover.is_empty()).then(|| baseline_hover.trim_end().to_string());

                RowView {
                    ext: row.ext.clone(),
                    category_id: row.category.clone(),
                    category_name: self.config.category_name(&row.category),
                    state_label,
                    state_color,
                    state_hover,
                    current_name,
                    current_hover,
                    current_empty,
                    baseline_name,
                    baseline_hover,
                    baseline_recorded,
                    can_restore: self.snapshot.entries.contains_key(&row.ext)
                        && !row.locked
                        && row.error.is_none()
                        && row.state() != AssocState::Synced,
                    locked: row.locked,
                    can_force: row.locked
                        && row.error.is_none()
                        && self.snapshot.entries.contains_key(&row.ext),
                    detail: detail_text(row),
                }
            })
            .collect();

        let selectable: Vec<usize> = indices
            .iter()
            .copied()
            .filter(|&index| !self.rows[index].locked && self.rows[index].error.is_none())
            .collect();
        let checked_selectable = selectable
            .iter()
            .filter(|&&index| self.selected.contains(&self.rows[index].ext))
            .count();
        let mut all = !selectable.is_empty() && checked_selectable == selectable.len();
        let mut toggle_all: Option<bool> = None;
        let mut shift_click: Option<(bool, bool, usize)> = None;
        let mut chosen_category: Option<(String, String)> = None;
        let mut actions: Vec<RowAction> = Vec::new();
        let selected = &self.selected;

        let table_style = ui.style().visuals.table;
        let overhead = table_style.cell_margin.sum().x * 7.0 + table_style.outer_stroke.width * 2.0;
        let avail = (ui.available_width() - SCROLLBAR_ALLOWANCE - overhead).max(640.0);
        let snap_width =
            (avail - COL_CHECK - COL_EXT - COL_CAT - COL_STATE - COL_CURRENT - COL_ACTION)
                .max(COL_SNAP);

        use egui_extras::{Column, TableBuilder};
        TableBuilder::new(ui)
            .id_salt("assocsnap_table")
            .striped(true)
            .resizable(false)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(COL_CHECK))
            .column(Column::exact(COL_EXT))
            .column(Column::exact(COL_CAT))
            .column(Column::exact(COL_STATE))
            .column(Column::exact(COL_CURRENT))
            .column(Column::exact(snap_width))
            .column(Column::exact(COL_ACTION))
            .header(30.0, |mut header| {
                header.col(|ui| {
                    if ui
                        .checkbox(&mut all, "")
                        .on_hover_text("全选 / 取消全选当前筛选结果")
                        .clicked()
                    {
                        toggle_all = Some(all);
                    }
                });
                let head = |ui: &mut egui::Ui, text: &str| {
                    ui.label(
                        RichText::new(text)
                            .small()
                            .strong()
                            .color(Color32::from_gray(0x55)),
                    );
                };
                for title in ["扩展名", "分类", "状态", "当前程序", "快照基准", "操作"]
                {
                    header.col(|ui| head(ui, title));
                }
            })
            .body(|body| {
                body.rows(ROW_H, total, |mut row| {
                    let position = row.index();
                    let view = &views[position];
                    let ext = view.ext.clone();
                    let checked_now = selected.contains(&ext);
                    row.set_selected(checked_now);

                    let mut checked = checked_now;
                    row.col(|ui| {
                        if ui.checkbox(&mut checked, "").clicked() {
                            let shift = ui.input(|input| input.modifiers.shift);
                            shift_click = Some((checked, shift, position));
                        }
                    });
                    row.col(|ui| {
                        let response = ui.add(
                            egui::Label::new(RichText::new(&view.ext).monospace().strong())
                                .truncate(),
                        );
                        let detail = view.detail.clone();
                        let ext = view.ext.clone();
                        response.on_hover_text(detail.clone()).context_menu(|ui| {
                            if ui.button("复制扩展名").clicked() {
                                ui.ctx().copy_text(ext.clone());
                                ui.close();
                            }
                            if ui.button("复制该行信息").clicked() {
                                ui.ctx().copy_text(detail.clone());
                                ui.close();
                            }
                        });
                    });
                    row.col(|ui| {
                        let response = egui::Frame::NONE
                            .fill(C_CAT_BG)
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(7, 1))
                            .show(ui, |ui| {
                                ui.label(RichText::new(&view.category_name).small().color(C_MUTED));
                            })
                            .response;
                        response.on_hover_text("右键可更改分类").context_menu(|ui| {
                            ui.label(RichText::new("更改分类").small().strong());
                            for (id, name) in &categories {
                                if ui.selectable_label(view.category_id == *id, name).clicked() {
                                    chosen_category = Some((ext.clone(), id.clone()));
                                    ui.close();
                                }
                            }
                        });
                    });
                    row.col(|ui| {
                        let response = ui.label(
                            RichText::new(format!("● {}", view.state_label))
                                .small()
                                .color(view.state_color),
                        );
                        if let Some(hover) = &view.state_hover {
                            response.on_hover_text(hover.clone());
                        }
                    });
                    row.col(|ui| {
                        let rich = if view.current_empty {
                            RichText::new(&view.current_name).small().color(C_MUTED)
                        } else {
                            RichText::new(&view.current_name).small()
                        };
                        let response = ui.add(egui::Label::new(rich).truncate());
                        let copy = view.current_hover.clone();
                        let name = view.current_name.clone();
                        if let Some(hover) = &view.current_hover {
                            response.clone().on_hover_text(hover.clone());
                        }
                        response.context_menu(|ui| {
                            if ui.button("复制程序名").clicked() {
                                ui.ctx().copy_text(name.clone());
                                ui.close();
                            }
                            if let Some(text) = &copy {
                                if ui.button("复制程序信息（路径 / ProgId）").clicked() {
                                    ui.ctx().copy_text(text.clone());
                                    ui.close();
                                }
                            }
                        });
                    });
                    row.col(|ui| {
                        let rich = if view.baseline_recorded {
                            RichText::new(&view.baseline_name).small()
                        } else {
                            RichText::new(&view.baseline_name).small().color(C_MUTED)
                        };
                        let response = ui.add(egui::Label::new(rich).truncate());
                        let copy = view.baseline_hover.clone();
                        let name = view.baseline_name.clone();
                        if let Some(hover) = &view.baseline_hover {
                            response.clone().on_hover_text(hover.clone());
                        }
                        response.context_menu(|ui| {
                            if ui.button("复制快照程序名").clicked() {
                                ui.ctx().copy_text(name.clone());
                                ui.close();
                            }
                            if let Some(text) = &copy {
                                if ui.button("复制快照信息（路径 / ProgId）").clicked() {
                                    ui.ctx().copy_text(text.clone());
                                    ui.close();
                                }
                            }
                        });
                    });
                    row.col(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let primary =
                            egui::Button::new(RichText::new("打开方式…").color(C_PRIMARY_TEXT))
                                .min_size(egui::vec2(0.0, BTN_H));
                        if ui
                            .add_enabled(!busy, primary)
                            .on_hover_text("选择一个应用来打开该类型的文件")
                            .clicked()
                        {
                            actions.push(RowAction::OpenWith(ext.clone()));
                        }
                        if view.locked {
                            if ui
                                .add_enabled(
                                    !busy && view.can_force,
                                    egui::Button::new(RichText::new("强制").color(C_WARN))
                                        .min_size(egui::vec2(56.0, BTN_H)),
                                )
                                .on_hover_text(
                                    "受 UCPD 保护：删除并重建 UserChoice 后强制按快照写入",
                                )
                                .clicked()
                            {
                                actions.push(RowAction::Force(ext.clone()));
                            }
                        } else if ui
                            .add_enabled(
                                !busy && view.can_restore,
                                egui::Button::new("恢复").min_size(egui::vec2(56.0, BTN_H)),
                            )
                            .on_hover_text(if view.can_restore {
                                "按快照恢复这一项"
                            } else {
                                "与快照一致、已锁定或快照中无记录"
                            })
                            .clicked()
                        {
                            actions.push(RowAction::Restore(ext.clone()));
                        }
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new("×").min_size(egui::vec2(32.0, BTN_H)),
                            )
                            .on_hover_text("从受管列表移除（不修改系统关联）")
                            .clicked()
                        {
                            actions.push(RowAction::Remove(ext.clone()));
                        }
                    });
                });
            });

        if let Some(select) = toggle_all {
            for &index in &selectable {
                let ext = self.rows[index].ext.clone();
                if select {
                    self.selected.insert(ext);
                } else {
                    self.selected.remove(&ext);
                }
            }
            self.anchor = None;
            // 勾选数显示在表格之前的筛选栏里，下一帧才能反映本次全选结果。
            ui.ctx().request_repaint();
        }

        if let Some((checked, shift, position)) = shift_click {
            let ext = views[position].ext.clone();
            if shift {
                if let Some(anchor) = self.anchor {
                    let low = anchor.min(position);
                    let high = anchor.max(position);
                    for &index in &indices[low..=high] {
                        let item = self.rows[index].ext.clone();
                        if checked {
                            self.selected.insert(item);
                        } else {
                            self.selected.remove(&item);
                        }
                    }
                } else if checked {
                    self.selected.insert(ext.clone());
                } else {
                    self.selected.remove(&ext);
                }
            } else if checked {
                self.selected.insert(ext.clone());
            } else {
                self.selected.remove(&ext);
            }
            self.anchor = Some(position);
            ui.ctx().request_repaint();
        }

        if let Some((ext, category)) = chosen_category {
            self.config.set_ext_category(&ext, &category);
            if let Some(row) = self.rows.iter_mut().find(|row| row.ext == ext) {
                row.category = category.clone();
            }
            self.save_config_quiet();
            let name = self.config.category_name(&category);
            self.status = format!("{ext} 已改为分类「{name}」");
        }

        for action in actions {
            match action {
                RowAction::Restore(ext) => {
                    let target = SnapshotTarget::active(&self.snapshot);
                    self.start_restore(vec![ext], target);
                }
                RowAction::Force(ext) => {
                    self.force_confirm = Some(ext);
                }
                RowAction::OpenWith(ext) => {
                    self.open_open_with_dialog(ext);
                }
                RowAction::Remove(ext) => {
                    self.remove_ext(&ext);
                }
            }
        }
    }

    // -- 动作 ---------------------------------------------------------------

    /// 以当前读取到的关联创建新快照；旧快照自动归档到 snapshots。
    fn create_snapshot_with(&mut self, name: String, note: String, ext_scope: Vec<String>) {
        let label = if ext_scope.is_empty() {
            "全部受管".to_string()
        } else {
            format!("所选 {} 项", ext_scope.len())
        };
        let mut snapshot = scanner::snapshot_from_rows(&self.rows, Some(&ext_scope))
            .with_meta(&name, &note, &label);
        if snapshot.entries.is_empty() {
            self.toast_err("当前没有可写入快照的关联，请先刷新或通过“打开方式”设置");
            return;
        }
        let count = snapshot.entries.len();
        match self.store.save_snapshot(&mut snapshot) {
            Ok(path) => {
                self.snapshot = snapshot;
                self.reload_snapshots();
                self.status = format!("已新建快照「{name}」：{count} 项 · {}", path.display());
                self.toast_ok(format!("已新建快照「{name}」（{count} 项）"));
            }
            Err(err) => self.toast_err(format!("新建快照失败：{err}")),
        }
        self.anchor = None;
    }

    fn open_create_snapshot_dialog(&mut self) {
        let default_name = format!(
            "快照 {}",
            self.snapshot
                .created_at
                .get(0..16)
                .map(|s| s.to_string())
                .unwrap_or_else(|| "当前".to_string())
        );
        self.create_snapshot_dialog = Some(CreateSnapshotDialog {
            name: default_name,
            note: String::new(),
            selected: self.scope_exts(true),
            filtered: self.scope_exts(false),
            category: self.category_exts(),
            category_label: self
                .category
                .as_ref()
                .map(|id| self.config.category_name(id))
                .unwrap_or_else(|| "（未选择分类）".to_string()),
            scope: if self.selected.is_empty() {
                Scope::Filtered
            } else {
                Scope::Selected
            },
        });
    }

    fn open_import_dialog(&mut self) {
        let managed: HashSet<String> = self.config.entries.iter().map(|e| e.ext.clone()).collect();
        self.import_dialog = Some(ImportDialog {
            items: Vec::new(),
            managed,
            checked: HashSet::new(),
            query: String::new(),
            category: self.new_category.clone(),
            loading: true,
            error: None,
        });
        self.start_import_system_exts();
    }

    fn add_imported_exts(&mut self, exts: Vec<String>, category: &str) {
        let mut added = 0usize;
        let mut errors = Vec::new();
        for ext in exts {
            match self.config.add_ext(&ext, category) {
                Ok(true) => added += 1,
                Ok(false) => {}
                Err(err) => errors.push(format!("{ext}: {err}")),
            }
        }
        if added > 0 {
            self.save_config_quiet();
            self.toast_ok(format!("已导入 {added} 个扩展名"));
            self.start_scan();
        } else if errors.is_empty() {
            self.toast_warn("没有新的扩展名可导入");
        }
        if !errors.is_empty() {
            self.toast_warn(format!("有 {} 项导入失败：{}", errors.len(), errors[0]));
        }
    }

    fn add_new_ext(&mut self) {
        let raw = self.new_ext.trim().to_string();
        if raw.is_empty() {
            self.toast_err("请输入扩展名，例如 .abc");
            return;
        }
        match self.config.add_ext(&raw, &self.new_category) {
            Ok(_) => {
                let normalized = crate::model::normalize_ext(&raw);
                self.save_config_quiet();
                self.new_ext.clear();
                self.status = format!("已添加受管扩展名 {normalized}");
                self.toast_ok(format!("已添加 {normalized} 到受管列表"));
                self.start_scan();
            }
            Err(err) => self.toast_err(err),
        }
    }

    fn remove_ext(&mut self, ext: &str) {
        self.config.remove_ext(ext);
        self.selected.remove(ext);
        self.rows.retain(|row| row.ext != ext);
        self.save_config_quiet();
        self.status = format!("已从受管列表移除 {ext}（未修改系统关联）");
        self.toast_ok(format!("已移除 {ext}（系统关联不受影响）"));
    }

    /// 当前分类筛选下的扩展名（未选分类时返回空）。
    fn category_exts(&self) -> Vec<String> {
        let Some(category) = &self.category else {
            return Vec::new();
        };
        self.rows
            .iter()
            .filter(|row| &row.category == category)
            .map(|row| row.ext.clone())
            .collect()
    }

    /// 把勾选项的关联信息以制表符分隔复制到剪贴板，便于粘进表格或聊天窗口。
    fn copy_selected(&mut self, ctx: &egui::Context) {
        let mut text = String::from("扩展名\t分类\t状态\t当前程序\t快照基准\n");
        let mut count = 0usize;
        for row in &self.rows {
            if !self.selected.contains(&row.ext) {
                continue;
            }
            count += 1;
            text.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\n",
                row.ext,
                self.config.category_name(&row.category),
                row.state().label(),
                row.current.display_name(),
                row.baseline_name()
            ));
        }
        if count == 0 {
            return;
        }
        ctx.copy_text(text);
        self.status = format!("已复制 {count} 个扩展名的关联信息");
        self.toast_ok(format!("已复制 {count} 个扩展名的关联信息"));
    }

    fn open_restore_dialog(&mut self) {
        let target = SnapshotTarget::active(&self.snapshot);
        let selected = filter_in_target(&self.scope_exts(true), &target);
        let filtered = filter_in_target(&self.scope_exts(false), &target);
        if selected.is_empty() && filtered.is_empty() {
            self.toast_warn("当前快照没有可恢复的记录");
            return;
        }
        let mut targets = vec![target];
        for snapshot in &self.snapshots {
            if snapshot.entries.is_empty() {
                continue;
            }
            targets.push(SnapshotTarget::from_snapshot(snapshot));
        }
        let category_label = self
            .category
            .as_ref()
            .map(|id| self.config.category_name(id))
            .unwrap_or_else(|| "当前筛选分类".to_string());
        self.restore_dialog = Some(RestoreDialog {
            targets,
            target_index: 0,
            selected,
            filtered,
            category: self.category_exts(),
            category_label,
            scope: Scope::Selected,
        });
    }

    fn open_apply_dialog(&mut self) {
        let selected = self.scope_exts(true);
        let filtered = self.scope_exts(false);
        if selected.is_empty() && filtered.is_empty() {
            self.toast_warn("没有可设置的扩展名");
            return;
        }
        let scope = if selected.is_empty() {
            Scope::Filtered
        } else {
            Scope::Selected
        };
        let program = self
            .config
            .programs
            .first()
            .map(|program| program.exe.clone())
            .unwrap_or_default();
        let category_label = self
            .category
            .as_ref()
            .map(|id| self.config.category_name(id))
            .unwrap_or_else(|| "当前筛选分类".to_string());
        self.apply_dialog = Some(ApplyDialog {
            selected,
            filtered,
            category: self.category_exts(),
            category_label,
            scope,
            program,
            error: None,
        });
    }

    // -- 窗口 ---------------------------------------------------------------

    fn windows(&mut self, ctx: &egui::Context) {
        self.restore_window(ctx);
        self.apply_window(ctx);
        self.force_window(ctx);
        self.create_snapshot_window(ctx);
        self.import_window(ctx);
        self.open_with_window(ctx);
        self.snapshots_window(ctx);
        self.help_window(ctx);
    }

    fn restore_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.restore_dialog.take() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new("一键恢复快照")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(500.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "按所选快照记录的默认程序恢复：只覆盖 UserChoice，不改动其它注册表设置。",
                    )
                    .small(),
                );
                ui.add_space(8.0);

                let names: Vec<String> = dialog.targets.iter().map(|t| t.name.clone()).collect();
                egui::ComboBox::from_id_salt("restore_snapshot_combo")
                    .selected_text(
                        names
                            .get(dialog.target_index)
                            .cloned()
                            .unwrap_or_else(|| "（无快照）".to_string()),
                    )
                    .width(420.0)
                    .show_ui(ui, |ui| {
                        for (index, name) in names.iter().enumerate() {
                            ui.selectable_value(&mut dialog.target_index, index, name);
                        }
                    });
                ui.add_space(8.0);

                let target = &dialog.targets[dialog.target_index.min(dialog.targets.len() - 1)];
                let selected_hits = filter_in_target(&dialog.selected, target);
                let filtered_hits = filter_in_target(&dialog.filtered, target);
                let category_hits = filter_in_target(&dialog.category, target);

                ui.radio_value(
                    &mut dialog.scope,
                    Scope::Selected,
                    format!("勾选项（快照中 {} 项）", selected_hits.len()),
                );
                ui.radio_value(
                    &mut dialog.scope,
                    Scope::Filtered,
                    format!("当前筛选结果（快照中 {} 项）", filtered_hits.len()),
                );
                ui.add_enabled_ui(!dialog.category.is_empty(), |ui| {
                    ui.radio_value(
                        &mut dialog.scope,
                        Scope::Category,
                        format!(
                            "分类「{}」（快照中 {} 项）",
                            dialog.category_label,
                            category_hits.len()
                        ),
                    );
                });
                ui.add_space(6.0);
                let list = match dialog.scope {
                    Scope::Selected => &selected_hits,
                    Scope::Filtered => &filtered_hits,
                    Scope::Category => &category_hits,
                };
                ui.label(RichText::new(preview_exts(list)).small().color(C_MUTED));
                ui.add_space(6.0);
                ui.label(
                    RichText::new("恢复前会在数据目录 backups/ 生成时间戳备份；已锁定项自动跳过。")
                        .small()
                        .color(C_MUTED),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.add(tool_button("开始恢复")).clicked() {
                        confirm = true;
                    }
                    if ui.add(tool_button("取消")).clicked() {
                        cancel = true;
                    }
                });
            });

        if confirm {
            let target = dialog.targets[dialog.target_index.min(dialog.targets.len() - 1)].clone();
            let exts = match dialog.scope {
                Scope::Selected => filter_in_target(&dialog.selected, &target),
                Scope::Filtered => filter_in_target(&dialog.filtered, &target),
                Scope::Category => filter_in_target(&dialog.category, &target),
            };
            if self.start_restore(exts, target) {
                return;
            }
        }
        if !cancel {
            self.restore_dialog = Some(dialog);
        }
    }

    fn apply_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.apply_dialog.take() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;

        egui::Window::new("批量应用打开方式")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(520.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("把下列扩展名统一设置为同一程序：写入 UserChoice（含校验哈希）并广播关联变更。")
                        .small(),
                );
                ui.add_space(8.0);
                ui.radio_value(
                    &mut dialog.scope,
                    Scope::Selected,
                    format!("勾选项（{} 项）", dialog.selected.len()),
                );
                ui.radio_value(
                    &mut dialog.scope,
                    Scope::Filtered,
                    format!("当前筛选结果（{} 项）", dialog.filtered.len()),
                );
                ui.add_enabled_ui(!dialog.category.is_empty(), |ui| {
                    ui.radio_value(
                        &mut dialog.scope,
                        Scope::Category,
                        format!(
                            "分类「{}」（{} 项）",
                            dialog.category_label,
                            dialog.category.len()
                        ),
                    );
                });
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    ui.label("程序：");
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.program)
                            .desired_width(320.0)
                            .hint_text(r"C:\Path\app.exe"),
                    );
                    if ui.add(tool_button("浏览…")).clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .set_title("选择目标程序")
                            .add_filter("可执行文件", &["exe"])
                            .pick_file()
                        {
                            dialog.program = path.display().to_string();
                        }
                    }
                });

                let programs = self.config.programs.clone();
                if !programs.is_empty() {
                    egui::ComboBox::from_id_salt("apply_program_combo")
                        .selected_text("最近使用")
                        .width(320.0)
                        .show_ui(ui, |ui| {
                            for program in &programs {
                                let label = if program.name.is_empty() {
                                    program.exe.clone()
                                } else {
                                    format!("{}  ·  {}", program.name, program.exe)
                                };
                                if ui
                                    .selectable_label(
                                        program.exe.eq_ignore_ascii_case(dialog.program.trim()),
                                        label,
                                    )
                                    .clicked()
                                {
                                    dialog.program = program.exe.clone();
                                }
                            }
                        });
                }

                let trimmed = dialog.program.trim().to_string();
                if !trimmed.is_empty() && !Path::new(&trimmed).is_file() {
                    ui.label(
                        RichText::new("该路径不存在或不是可执行文件")
                            .small()
                            .color(C_ERR),
                    );
                }
                if let Some(error) = &dialog.error {
                    ui.label(RichText::new(error).small().color(C_ERR));
                }

                ui.add_space(10.0);
                let list = match dialog.scope {
                    Scope::Selected => &dialog.selected,
                    Scope::Filtered => &dialog.filtered,
                    Scope::Category => &dialog.category,
                };
                ui.label(RichText::new(preview_exts(list)).small().color(C_MUTED));

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.add(tool_button("应用")).clicked() {
                        confirm = true;
                    }
                    if ui.add(tool_button("取消")).clicked() {
                        cancel = true;
                    }
                });
            });

        if confirm {
            let exts = match dialog.scope {
                Scope::Selected => dialog.selected.clone(),
                Scope::Filtered => dialog.filtered.clone(),
                Scope::Category => dialog.category.clone(),
            };
            let program = dialog.program.trim().to_string();
            if program.is_empty() {
                dialog.error = Some("请先选择目标程序".to_string());
            } else if !Path::new(&program).is_file() {
                dialog.error = Some(format!("目标程序不存在：{program}"));
            } else if self.start_apply(exts, program) {
                return;
            }
        }
        if !cancel {
            self.apply_dialog = Some(dialog);
        }
    }

    fn force_window(&mut self, ctx: &egui::Context) {
        let Some(ext) = self.force_confirm.clone() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new(format!("强制修改 {ext} 的默认打开方式"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .default_width(560.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "这一项被 Windows 的 UCPD 保护锁定：注册表 ACL 里给当前用户加了\
                         “SetValue 拒绝”，普通写入会报“拒绝访问”。",
                    )
                    .small(),
                );
                ui.label(
                    RichText::new(
                        "强制模式不会修改系统权限，而是删除这个扩展名的 UserChoice 键再按快照重建\
                         （重建出来的键继承父键权限，可以写入并写入合法校验哈希）。",
                    )
                    .small(),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "代价：该扩展名原有的“打开方式”历史会被清空；Windows 更新或重启后可能\
                         重新加锁，需要再次强制。",
                    )
                    .small()
                    .color(C_WARN),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.add(tool_button("强制恢复")).clicked() {
                        confirm = true;
                    }
                    if ui.add(tool_button("取消")).clicked() {
                        cancel = true;
                    }
                });
            });
        if confirm {
            self.force_confirm = None;
            self.start_force(ext);
            return;
        }
        if cancel {
            self.force_confirm = None;
        }
    }

    fn create_snapshot_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.create_snapshot_dialog.take() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new("新建快照")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(500.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("名称");
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.name)
                            .desired_width(380.0)
                            .hint_text("例如：游戏手柄前"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("备注");
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.note)
                            .desired_width(380.0)
                            .hint_text("可选：这次快照的用途"),
                    );
                });
                ui.add_space(8.0);
                ui.label(RichText::new("快照范围").small().strong());
                ui.radio_value(
                    &mut dialog.scope,
                    Scope::Selected,
                    format!("勾选项（{} 项）", dialog.selected.len()),
                );
                ui.radio_value(
                    &mut dialog.scope,
                    Scope::Filtered,
                    format!("当前筛选结果（{} 项）", dialog.filtered.len()),
                );
                ui.add_enabled_ui(!dialog.category.is_empty(), |ui| {
                    ui.radio_value(
                        &mut dialog.scope,
                        Scope::Category,
                        format!(
                            "分类「{}」（{} 项）",
                            dialog.category_label,
                            dialog.category.len()
                        ),
                    );
                });
                ui.add_space(6.0);
                let list = match dialog.scope {
                    Scope::Selected => &dialog.selected,
                    Scope::Filtered => &dialog.filtered,
                    Scope::Category => &dialog.category,
                };
                ui.label(RichText::new(preview_exts(list)).small().color(C_MUTED));
                ui.add_space(6.0);
                ui.label(
                    RichText::new("未记录的扩展名不会写入快照；空快照不会被创建。")
                        .small()
                        .color(C_MUTED),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.add(tool_button("保存快照")).clicked() {
                        confirm = true;
                    }
                    if ui.add(tool_button("取消")).clicked() {
                        cancel = true;
                    }
                });
            });

        if confirm {
            let name = dialog.name.trim().to_string();
            if name.is_empty() {
                self.create_snapshot_dialog = Some(dialog);
                self.toast_err("请填写快照名称");
                return;
            }
            let scope = match dialog.scope {
                Scope::Selected => dialog.selected.clone(),
                Scope::Filtered => dialog.filtered.clone(),
                Scope::Category => dialog.category.clone(),
            };
            self.create_snapshot_with(name, dialog.note.trim().to_string(), scope);
            return;
        }
        if !cancel {
            self.create_snapshot_dialog = Some(dialog);
        }
    }

    fn import_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.import_dialog.take() else {
            return;
        };
        let mut cancel = false;
        let mut do_import = false;
        let mut reload = false;

        egui::Window::new("从系统导入扩展名")
            .collapsible(false)
            .resizable(true)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(640.0)
            .default_height(520.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("过滤");
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.query)
                            .desired_width(260.0)
                            .hint_text("扩展名 / 当前程序"),
                    );
                    if ui.add(tool_button("重新读取")).clicked() {
                        reload = true;
                    }
                    ui.separator();
                    ui.label("导入分类");
                    egui::ComboBox::from_id_salt("import_category")
                        .selected_text(dialog_category_name(
                            &dialog.category,
                            &self.config.categories,
                        ))
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            for category in &self.config.categories {
                                ui.selectable_value(
                                    &mut dialog.category,
                                    category.id.clone(),
                                    category.name.clone(),
                                );
                            }
                        });
                });
                ui.add_space(4.0);

                let query = dialog.query.trim().to_lowercase();
                let visible: Vec<usize> = dialog
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        if query.is_empty() {
                            return true;
                        }
                        item.ext.contains(&query)
                            || item.assoc.display_name().to_lowercase().contains(&query)
                            || item
                                .assoc
                                .prog_id
                                .as_deref()
                                .unwrap_or_default()
                                .to_lowercase()
                                .contains(&query)
                    })
                    .map(|(index, _)| index)
                    .collect();

                let importable: Vec<String> = visible
                    .iter()
                    .map(|&index| dialog.items[index].ext.clone())
                    .filter(|ext| !dialog.managed.contains(ext))
                    .collect();
                let all_checked = !importable.is_empty()
                    && importable.iter().all(|ext| dialog.checked.contains(ext));
                let checked_visible = dialog
                    .checked
                    .iter()
                    .filter(|ext| importable.contains(ext))
                    .count();

                ui.label(
                    RichText::new(format!(
                        "候选 {} 项 · 可导入 {} 项 · 已勾选 {} 项",
                        visible.len(),
                        importable.len(),
                        checked_visible
                    ))
                    .small()
                    .color(C_MUTED),
                );
                ui.add_space(4.0);

                if dialog.loading {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.add(egui::Spinner::new().size(20.0));
                        ui.label(
                            RichText::new("正在读取系统已注册的扩展名…")
                                .small()
                                .color(C_MUTED),
                        );
                    });
                } else if visible.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("没有匹配的扩展名").small().color(C_MUTED));
                    });
                } else {
                    let mut toggle_all: Option<bool> = None;
                    let mut toggled: Option<(String, bool)> = None;
                    use egui_extras::{Column, TableBuilder};
                    let body_height = (ui.available_height() - 56.0).max(180.0);
                    let body_width = ui.available_width();
                    ui.allocate_ui_with_layout(
                        egui::vec2(body_width, body_height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            TableBuilder::new(ui)
                                .id_salt("import_table")
                                .striped(true)
                                .resizable(false)
                                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                                .column(Column::exact(32.0))
                                .column(Column::exact(110.0))
                                .column(Column::remainder())
                                .column(Column::exact(96.0))
                                .header(30.0, |mut header| {
                                    header.col(|ui| {
                                        let mut all = all_checked;
                                        if ui
                                            .checkbox(&mut all, "")
                                            .on_hover_text("全选 / 取消全选可导入项")
                                            .clicked()
                                        {
                                            toggle_all = Some(all);
                                        }
                                    });
                                    header.col(|ui| head_label(ui, "扩展名"));
                                    header.col(|ui| head_label(ui, "当前关联程序"));
                                    header.col(|ui| head_label(ui, "状态"));
                                })
                                .body(|body| {
                                    body.rows(ROW_H, visible.len(), |mut row| {
                                        let index = visible[row.index()];
                                        let item = &dialog.items[index];
                                        let managed = dialog.managed.contains(&item.ext);
                                        let name = item.display_name();
                                        let empty = item.assoc.is_empty();
                                        let mut checked = dialog.checked.contains(&item.ext);
                                        row.col(|ui| {
                                            let response = ui.add_enabled(
                                                !managed,
                                                egui::Checkbox::new(&mut checked, ""),
                                            );
                                            if response.changed() {
                                                toggled = Some((item.ext.clone(), checked));
                                            }
                                        });
                                        row.col(|ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&item.ext)
                                                        .monospace()
                                                        .color(Color32::from_gray(0x33)),
                                                )
                                                .truncate(),
                                            );
                                        });
                                        row.col(|ui| {
                                            ui.add(
                                                egui::Label::new(RichText::new(name).color(
                                                    if empty {
                                                        C_MUTED
                                                    } else {
                                                        Color32::from_gray(0x44)
                                                    },
                                                ))
                                                .truncate(),
                                            );
                                        });
                                        row.col(|ui| {
                                            if managed {
                                                ui.label(
                                                    RichText::new("已在列表")
                                                        .small()
                                                        .color(C_MUTED),
                                                );
                                            } else if empty {
                                                ui.label(
                                                    RichText::new("无关联").small().color(C_MUTED),
                                                );
                                            } else {
                                                ui.label(
                                                    RichText::new("可导入").small().color(C_OK),
                                                );
                                            }
                                        });
                                    });
                                });
                        },
                    );
                    if let Some(select) = toggle_all {
                        for ext in &importable {
                            if select {
                                dialog.checked.insert(ext.clone());
                            } else {
                                dialog.checked.remove(ext);
                            }
                        }
                    }
                    if let Some((ext, checked)) = toggled {
                        if checked {
                            dialog.checked.insert(ext);
                        } else {
                            dialog.checked.remove(&ext);
                        }
                    }
                }

                if let Some(error) = &dialog.error {
                    ui.label(RichText::new(error).small().color(C_ERR));
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(tool_button("导入所选")).clicked() {
                        do_import = true;
                    }
                    if ui.add(tool_button("关闭")).clicked() {
                        cancel = true;
                    }
                });
            });

        if do_import {
            let category = dialog.category.clone();
            let exts: Vec<String> = dialog
                .checked
                .iter()
                .filter(|ext| !dialog.managed.contains(*ext))
                .cloned()
                .collect();
            if exts.is_empty() {
                dialog.error = Some("请先勾选要导入的扩展名".to_string());
            } else {
                self.add_imported_exts(exts, &category);
                self.import_dialog = None;
                return;
            }
        }
        if reload {
            self.import_dialog = Some(dialog);
            self.start_import_system_exts();
            return;
        }
        if !cancel {
            self.import_dialog = Some(dialog);
        }
    }

    fn open_with_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.open_with_dialog.take() else {
            return;
        };
        let mut apply = false;
        let mut cancel = false;
        let mut browse_done = false;

        egui::Window::new(format!("打开方式 · {}", dialog.ext))
            .collapsible(false)
            .resizable(true)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(560.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!(
                        "选择一个应用来打开 {} 文件，或从磁盘指定程序。",
                        dialog.ext
                    ))
                    .small(),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.query)
                            .desired_width(300.0)
                            .hint_text("过滤程序"),
                    );
                    if ui.add(tool_button("浏览…")).clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .set_title("选择打开程序")
                            .add_filter("可执行文件", &["exe"])
                            .pick_file()
                        {
                            let exe = path.display().to_string();
                            dialog.candidates.insert(
                                0,
                                AppCandidate {
                                    name: path
                                        .file_stem()
                                        .map(|stem| stem.to_string_lossy().to_string())
                                        .unwrap_or_else(|| exe.clone()),
                                    exe: Some(exe),
                                    prog_id: None,
                                    current: false,
                                },
                            );
                            dialog.picked = Some(0);
                        }
                        browse_done = true;
                    }
                });
                ui.add_space(6.0);
                ui.separator();

                if dialog.loading {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        ui.add(egui::Spinner::new().size(18.0));
                        ui.label(RichText::new("正在收集候选程序…").small().color(C_MUTED));
                    });
                } else if dialog.candidates.is_empty() {
                    ui.add_space(16.0);
                    ui.label(
                        RichText::new("没有找到候选程序，请用“浏览…”直接指定，或在 Windows 设置里添加默认应用。")
                            .small()
                            .color(C_MUTED),
                    );
                } else {
                    let query = dialog.query.trim().to_lowercase();
                    egui::ScrollArea::vertical()
                        .max_height(300.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let mut visible = 0usize;
                            for index in 0..dialog.candidates.len() {
                                let haystack = {
                                    let candidate = &dialog.candidates[index];
                                    format!(
                                        "{} {} {}",
                                        candidate.name,
                                        candidate.exe.as_deref().unwrap_or_default(),
                                        candidate.prog_id.as_deref().unwrap_or_default()
                                    )
                                    .to_lowercase()
                                };
                                if !query.is_empty() && !haystack.contains(&query) {
                                    continue;
                                }
                                let (name, subtitle, current, applyable) = {
                                    let candidate = &dialog.candidates[index];
                                    (
                                        candidate.name.clone(),
                                        candidate.subtitle(),
                                        candidate.current,
                                        candidate.applyable(),
                                    )
                                };
                                let selected = dialog.picked == Some(index);
                                let fill = if selected {
                                    C_SELECTED
                                } else if visible % 2 == 1 {
                                    C_STRIPE
                                } else {
                                    Color32::WHITE
                                };
                                visible += 1;
                                let inner = egui::Frame::NONE
                                    .fill(fill)
                                    .inner_margin(Margin::symmetric(10, 7))
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            // 单选按钮负责“选中”，行内文字保持可拖选、可复制。
                                            if ui
                                                .add_enabled(
                                                    applyable,
                                                    egui::RadioButton::new(selected, ""),
                                                )
                                                .on_hover_text("选择这个程序")
                                                .clicked()
                                            {
                                                dialog.picked = Some(index);
                                            }
                                            let name_response = ui.add(
                                                egui::Label::new(
                                                    RichText::new(&name)
                                                        .strong()
                                                        .color(Color32::from_gray(0x33)),
                                                )
                                                .truncate(),
                                            );
                                            let copy_name = name.clone();
                                            let copy_subtitle = subtitle.clone();
                                            name_response.context_menu(|ui| {
                                                if ui.button("复制程序名").clicked() {
                                                    ui.ctx().copy_text(copy_name.clone());
                                                    ui.close();
                                                }
                                                if !copy_subtitle.is_empty()
                                                    && ui.button("复制程序路径").clicked()
                                                {
                                                    ui.ctx().copy_text(copy_subtitle.clone());
                                                    ui.close();
                                                }
                                            });
                                            if current {
                                                ui.label(
                                                    RichText::new("当前").small().color(C_OK),
                                                );
                                            }
                                            if !applyable {
                                                ui.label(
                                                    RichText::new("不可直接设置")
                                                        .small()
                                                        .color(C_WARN),
                                                );
                                            }
                                        });
                                        if !subtitle.is_empty() {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&subtitle).small().color(C_MUTED),
                                                )
                                                .truncate(),
                                            );
                                        }
                                    });
                                inner.response.on_hover_text(if subtitle.is_empty() {
                                    name.clone()
                                } else {
                                    format!("{name}\n{subtitle}")
                                });
                            }
                        });
                }

                if let Some(error) = &dialog.error {
                    ui.label(RichText::new(error).small().color(C_ERR));
                }
                if dialog.candidates.is_empty() && !dialog.loading {
                    if ui.add(tool_button("打开 Windows 默认应用设置")).clicked() {
                        registry_ops::open_default_apps_settings();
                    }
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(tool_button("确定")).clicked() {
                        apply = true;
                    }
                    if ui.add(tool_button("取消")).clicked() {
                        cancel = true;
                    }
                });
            });

        if apply {
            let candidate = dialog
                .picked
                .and_then(|index| dialog.candidates.get(index).cloned());
            match candidate {
                Some(candidate) if candidate.applyable() => {
                    self.apply_single(&dialog.ext, &candidate);
                    return;
                }
                _ => {
                    dialog.error = Some("请先选择一个带可执行文件路径的程序".to_string());
                }
            }
        }
        if browse_done {
            dialog.error = None;
        }
        if !cancel {
            self.open_with_dialog = Some(dialog);
        }
    }

    fn snapshots_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_snapshots;
        let mut action: Option<(String, &'static str)> = None;
        egui::Window::new("快照管理")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(680.0)
            .default_height(420.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("每一份快照都保存在数据目录 snapshots/ 下；只有“当前基准”参与主列表的同步状态判断。")
                        .small()
                        .color(C_MUTED),
                );
                ui.add_space(6.0);
                let active_id = self.snapshot.id.clone();
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.snapshots.is_empty() {
                            ui.label(RichText::new("还没有历史快照").small().color(C_MUTED));
                        }
                        for snapshot in &self.snapshots {
                            let active = snapshot.id == active_id;
                            let has_name = !snapshot.name.trim().is_empty();
                            egui::Frame::NONE
                                .fill(if active { C_PRIMARY_BG } else { Color32::WHITE })
                                .stroke(Stroke::new(1.0, C_LINE))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let title_copy = format!(
                                            "{}\n创建于 {} · {} 项\nid: {}\n范围: {}",
                                            snapshot.display_name(),
                                            snapshot.created_at,
                                            snapshot.entries.len(),
                                            snapshot.id,
                                            snapshot.scope_label()
                                        );
                                        ui.label(
                                            RichText::new(snapshot.display_name())
                                                .strong()
                                                .color(if active { C_PRIMARY_TEXT } else { Color32::BLACK }),
                                        )
                                        .context_menu(|ui| {
                                            if ui.button("复制快照信息").clicked() {
                                                ui.ctx().copy_text(title_copy.clone());
                                                ui.close();
                                            }
                                        });
                                        if active {
                                            ui.label(RichText::new("当前基准").small().color(C_PRIMARY_TEXT));
                                        }
                                        let scope = snapshot.scope_label();
                                        let partial = !scope.is_empty()
                                            && scope != "全部"
                                            && scope != "全部受管"
                                            && !scope.starts_with("全部");
                                        let meta = if has_name {
                                            format!("创建于 {} · {} 项", snapshot.created_at, snapshot.entries.len())
                                        } else {
                                            format!("{} 项", snapshot.entries.len())
                                        };
                                        ui.label(RichText::new(meta).small().color(C_MUTED));
                                        if partial {
                                            ui.label(
                                                RichText::new(format!("所选 {} 项", snapshot.entries.len()))
                                                    .small()
                                                    .color(C_PRIMARY_TEXT),
                                            );
                                        }
                                    });
                                    if !snapshot.note.is_empty() {
                                        ui.label(RichText::new(&snapshot.note).small().color(C_MUTED));
                                    }
                                    ui.horizontal(|ui| {
                                        let id = snapshot.id.clone();
                                        if ui
                                            .add_enabled(!active, tool_button("设为基准"))
                                            .clicked()
                                        {
                                            action = Some((id.clone(), "active"));
                                        }
                                        if ui.add(tool_button("按此快照恢复…")).clicked() {
                                            action = Some((id.clone(), "restore"));
                                        }
                                        if ui.add(tool_button("删除")).clicked() {
                                            action = Some((id.clone(), "delete"));
                                        }
                                    });
                                });
                            ui.add_space(4.0);
                        }
                    });
                ui.add_space(6.0);
                if ui.add(tool_button("打开快照目录")).clicked() {
                    let dir = self.store.snapshots_dir().display().to_string();
                    let _ = std::process::Command::new("explorer").arg(dir).spawn();
                }
            });
        self.show_snapshots = open;

        if let Some((id, kind)) = action {
            match kind {
                "active" => match self.store.set_active_snapshot(&id) {
                    Ok(snapshot) => {
                        self.snapshot = snapshot;
                        self.reload_snapshots();
                        self.status =
                            format!("已切换当前基准快照：{}", self.snapshot.display_name());
                        self.toast_ok("已切换当前基准快照");
                        self.start_scan();
                    }
                    Err(err) => self.toast_err(format!("切换基准失败：{err}")),
                },
                "restore" => {
                    if let Some(snapshot) = self.snapshots.iter().find(|s| s.id == id) {
                        let target = SnapshotTarget::from_snapshot(snapshot);
                        let exts: Vec<String> =
                            self.rows.iter().map(|row| row.ext.clone()).collect();
                        let hits = filter_in_target(&exts, &target);
                        if hits.is_empty() {
                            self.toast_warn("该快照与当前受管列表没有交集");
                        } else if self.start_restore(hits, target) {
                            self.show_snapshots = false;
                        }
                    }
                }
                "delete" => match self.store.delete_snapshot(&id) {
                    Ok(()) => {
                        self.reload_snapshots();
                        self.status = "已删除快照".to_string();
                        self.toast_ok("已删除快照");
                    }
                    Err(err) => self.toast_err(format!("删除快照失败：{err}")),
                },
                _ => {}
            }
        }
    }

    fn help_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_help;
        egui::Window::new("关于 AssocSnap")
            .open(&mut open)
            .collapsible(false)
            .default_width(540.0)
            .show(ctx, |ui| {
                ui.label(RichText::new("AssocSnap").size(16.0).strong());
                ui.label(
                    RichText::new(
                        "用“快照”记录默认打开方式的基准，随时一键恢复；写入前校验、写入后回读，受保护项会明确标出而不是假装成功。",
                    )
                    .small(),
                );
                ui.add_space(10.0);
                ui.label(RichText::new("数据文件").strong());
                egui::Grid::new("assocsnap_help_grid")
                    .num_columns(2)
                    .spacing([18.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("数据目录");
                        ui.label(
                            RichText::new(self.store.root().display().to_string())
                                .monospace()
                                .small(),
                        );
                        ui.end_row();
                        ui.label("配置");
                        ui.label(RichText::new("config.json：受管扩展名、分类、已记住的程序").small());
                        ui.end_row();
                        ui.label("快照");
                        ui.label(RichText::new("snapshot.json：当前基准；snapshots/ 保存每份命名快照").small());
                        ui.end_row();
                        ui.label("恢复备份");
                        ui.label(RichText::new("backups/backup_YYYYMMDD_HHMMSS.json：每次应用/恢复前的现场").small());
                        ui.end_row();
                        ui.label("权限清单");
                        ui.label(RichText::new("permissions_snapshot.json：--dump-locked 的输出").small());
                        ui.end_row();
                        ui.label("自检日志");
                        ui.label(RichText::new("selftest.log：--selftest 的哈希校验与读写结果").small());
                        ui.end_row();
                    });

                ui.add_space(10.0);
                ui.label(RichText::new("为什么有些项是“已锁定”").strong());
                for line in [
                    "组策略 NoFileAssociate 生效；",
                    "Windows 用户选择保护驱动（UCPD）正在保护该扩展名；",
                    "当前用户对该扩展名的 FileExts 键没有写权限（家庭版/受管账户较常见）。",
                ] {
                    ui.label(RichText::new(format!("· {line}")).small().color(C_MUTED));
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "锁定项不会被勾选写入，恢复时自动跳过；“已变更”表示当前值已偏离快照，点数最多的前三类会排在最上。",
                    )
                    .small()
                    .color(C_MUTED),
                );

                if !self.notes.is_empty() {
                    ui.add_space(10.0);
                    ui.label(RichText::new("读取提示").strong().color(C_WARN));
                    for note in &self.notes {
                        ui.label(RichText::new(format!("· {note}")).small().color(C_WARN));
                    }
                }

                ui.add_space(10.0);
                if ui.add(tool_button("打开数据目录")).clicked() {
                    open_data_dir(&self.store);
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "「打开方式…」是应用内选择器：Win10+ 的系统对话框已不允许直接改默认关联。可导入系统已注册的扩展名，也可用「快照管理」切换基准或按历史快照恢复。",
                    )
                    .small()
                    .color(C_MUTED),
                );
            });
        self.show_help = open;
    }

    fn show_toast(&mut self, ctx: &egui::Context) {
        let expired = self
            .toast
            .as_ref()
            .map(|toast| toast.at.elapsed() > Duration::from_secs(5))
            .unwrap_or(false);
        if expired {
            self.toast = None;
            return;
        }
        let Some(toast) = self.toast.as_ref() else {
            return;
        };
        let kind = toast.kind;
        let text = toast.text.clone();
        egui::Area::new(egui::Id::unique("assocsnap_toast"))
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 84.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(kind.fill())
                    .stroke(Stroke::new(1.0, Color32::from_black_alpha(40)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(16, 9))
                    .show(ui, |ui| {
                        ui.label(RichText::new(text).color(Color32::WHITE).strong());
                    });
            });
        ctx.request_repaint_after(Duration::from_millis(250));
    }
}

// ---------------------------------------------------------------------------
// eframe::App
// ---------------------------------------------------------------------------

impl eframe::App for AssocSnapApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.pending_startup_scan {
            self.pending_startup_scan = false;
            self.start_scan();
        }
        self.poll();

        // 开发期截图辅助：ASSOCSNAP_DEBUG_WINDOW=openwith:<ext>|snapshots|import 会自动打开对应窗口。
        #[cfg(debug_assertions)]
        {
            let want = std::env::var("ASSOCSNAP_DEBUG_WINDOW").unwrap_or_default();
            let want = want.trim().to_string();
            let idle = self.job.is_none() && !self.rows.is_empty();
            if idle && !want.is_empty() {
                if let Some(ext) = want.strip_prefix("openwith:") {
                    if self.open_with_dialog.is_none() {
                        self.open_open_with_dialog(crate::model::normalize_ext(ext));
                    }
                } else if want == "snapshots" && !self.show_snapshots {
                    self.show_snapshots = true;
                } else if want == "import" && self.import_dialog.is_none() {
                    self.open_import_dialog();
                }
            }
        }

        self.top_panel(ui);
        self.status_panel(ui);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(Color32::WHITE)
                    .inner_margin(Margin::symmetric(12, 6)),
            )
            .show(ui, |ui| {
                self.table(ui);
            });
        self.windows(&ctx);
        self.show_toast(&ctx);

        if self.job.as_ref().is_some_and(|job| job.progress.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(90));
        }
    }
}

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

/// 工具栏 / 对话框 / 表格行内统一的按钮样式：同一最小高度与内边距。
fn tool_button(text: &'static str) -> egui::Button<'static> {
    egui::Button::new(text).min_size(egui::vec2(0.0, BTN_H))
}

/// 表头列标题。
fn head_label(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .small()
            .strong()
            .color(Color32::from_gray(0x55)),
    );
}

fn detail_text(row: &Row) -> String {
    let mut text = format!("扩展名：{}", row.ext);
    if let Some(prog_id) = &row.current.prog_id {
        text.push_str(&format!("\nProgId：{prog_id}"));
    }
    if let Some(exe) = &row.current.exe {
        text.push_str(&format!("\n程序：{exe}"));
    }
    if let Some(command) = &row.current.command {
        text.push_str(&format!("\n命令：{command}"));
    }
    text.push_str(&format!(
        "\n来源：{}",
        if row.current.user_choice {
            "用户选择（UserChoice）"
        } else {
            "系统默认"
        }
    ));
    if row.locked {
        text.push_str(&format!("\n锁定：{}", row.locked_reason));
    }
    if let Some(error) = &row.error {
        text.push_str(&format!("\n读取错误：{error}"));
    }
    text
}

fn preview_exts(list: &[String]) -> String {
    if list.is_empty() {
        return "（无）".to_string();
    }
    let shown: Vec<&str> = list.iter().take(12).map(String::as_str).collect();
    let mut text = shown.join("、");
    if list.len() > shown.len() {
        text.push_str(&format!(" 等 {} 项", list.len()));
    }
    text
}

fn compose_details(summary: &str, details: &[String]) -> String {
    let mut text = summary.to_string();
    if let Some(first) = details.first() {
        text.push_str(&format!("；{first}"));
    }
    if details.len() > 1 {
        text.push_str(&format!(" 等 {} 条明细", details.len()));
    }
    text
}

fn filter_in_target(exts: &[String], target: &SnapshotTarget) -> Vec<String> {
    exts.iter()
        .filter(|ext| target.contains(ext.as_str()))
        .cloned()
        .collect()
}

fn dialog_category_name(id: &str, categories: &[crate::model::Category]) -> String {
    categories
        .iter()
        .find(|category| category.id == id)
        .map(|category| category.name.clone())
        .unwrap_or_else(|| id.to_string())
}

fn open_data_dir(store: &Store) {
    let dir = store.root().display().to_string();
    let _ = std::process::Command::new("explorer").arg(dir).spawn();
}
