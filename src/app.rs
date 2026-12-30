use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

use cpui::{
    App, AppControl, Bitmap, FileDialog, FileDialogOutcome, IconName, Ui, Window,
};
use cpui_desktop::SingleInstance;

use crate::context_menu;
use crate::logging;
use crate::platform;
use crate::worker::{self, FileResult, JobEvent, JobKind};

pub const APP_ID: &str = "com.brovast.pdfrepwd";
const REPO_URL: &str = "https://github.com/brovast/PDFRePWD";
const MAX_LOG_LINES: usize = 500;
const DIALOG_REMOVE_FILES: &str = "pdfrepwd.dialog.remove.files";
const DIALOG_REMOVE_FOLDER: &str = "pdfrepwd.dialog.remove.folder";
const DIALOG_PROTECT_FILES: &str = "pdfrepwd.dialog.protect.files";
const DIALOG_PROTECT_FOLDER: &str = "pdfrepwd.dialog.protect.folder";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Remove,
    Protect,
    About,
}

const TABS: [(Tab, &str); 3] = [
    (Tab::Remove, "限制密码移除"),
    (Tab::Protect, "批量加密"),
    (Tab::About, "关于与设置"),
];

#[derive(Debug, Clone, Copy)]
enum Tone {
    Info,
    Muted,
    Success,
    Error,
}

struct LogLine {
    text: String,
    tone: Tone,
}

struct RunningJob {
    kind: JobKind,
    rx: Receiver<JobEvent>,
    cancel: Arc<AtomicBool>,
    total: usize,
    done: usize,
    created: usize,
    skipped: usize,
    failed: usize,
}

struct FinishedInfo {
    total: usize,
    created: usize,
    skipped: usize,
    failed: usize,
    cancelled: bool,
    elapsed_ms: u128,
}

pub struct PdfRepwdApp {
    tab: Tab,
    remove_sel: Vec<PathBuf>,
    protect_sel: Vec<PathBuf>,
    protect_pw: String,
    pw_error: bool,
    job: Option<RunningJob>,
    log: Vec<LogLine>,
    app_icon: Option<Bitmap>,
    instance: Option<SingleInstance>,
    incoming: Vec<PathBuf>,
    context_menu: bool,
    context_message: Option<String>,
    initialized: bool,
}

impl PdfRepwdApp {
    pub fn new(instance: Option<SingleInstance>, initial: Vec<PathBuf>) -> Self {
        let app_icon = crate::icon::load_app_icon();
        Self {
            tab: Tab::Remove,
            remove_sel: Vec::new(),
            protect_sel: Vec::new(),
            protect_pw: String::new(),
            pw_error: false,
            job: None,
            log: Vec::new(),
            app_icon,
            instance,
            incoming: initial,
            context_menu: false,
            context_message: None,
            initialized: false,
        }
    }

    fn push_log(&mut self, tone: Tone, text: impl Into<String>) {
        if self.log.len() >= MAX_LOG_LINES {
            self.log.drain(0..50);
        }
        self.log.push(LogLine {
            text: text.into(),
            tone,
        });
    }

    fn add_paths_to(&mut self, paths: Vec<PathBuf>, tab: Tab) -> usize {
        let target = match tab {
            Tab::Protect => &mut self.protect_sel,
            _ => &mut self.remove_sel,
        };
        let before = target.len();
        for path in paths {
            if path.exists() && !target.contains(&path) {
                target.push(path);
            }
        }
        target.len() - before
    }

    fn poll_job(&mut self) {
        let mut logs: Vec<(Tone, String)> = Vec::new();
        let mut finished: Option<FinishedInfo> = None;
        if let Some(job) = self.job.as_mut() {
            loop {
                match job.rx.try_recv() {
                    Ok(JobEvent::FilesFound { files }) => {
                        let n = files.len();
                        job.total = n;
                        if n == 0 {
                            logs.push((
                                Tone::Muted,
                                "未找到可处理的文件（支持 PDF、DOCX、XLSX、PPTX）。".to_string(),
                            ));
                        } else {
                            logs.push((
                                Tone::Info,
                                format!("发现 {n} 个可处理的文件，开始{}…", job.kind.title()),
                            ));
                        }
                    }
                    Ok(JobEvent::FileFinished { path, result }) => {
                        job.done += 1;
                        let name = display_name(&path);
                        match result {
                            FileResult::Created(out) => {
                                job.created += 1;
                                logs.push((
                                    Tone::Success,
                                    format!("{} → 已生成 {}", name, display_name(&out)),
                                ));
                            }
                            FileResult::Skipped(reason) => {
                                job.skipped += 1;
                                logs.push((Tone::Muted, format!("{name}：{reason}")));
                            }
                            FileResult::Failed(err) => {
                                job.failed += 1;
                                logs.push((Tone::Error, format!("{name}：{err}")));
                            }
                        }
                    }
                    Ok(JobEvent::Finished {
                        total,
                        created,
                        skipped,
                        failed,
                        cancelled,
                        elapsed_ms,
                    }) => {
                        finished = Some(FinishedInfo {
                            total,
                            created,
                            skipped,
                            failed,
                            cancelled,
                            elapsed_ms,
                        });
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finished = Some(FinishedInfo {
                            total: job.total,
                            created: job.created,
                            skipped: job.skipped,
                            failed: job.failed,
                            cancelled: true,
                            elapsed_ms: 0,
                        });
                        break;
                    }
                }
            }
        }
        for (tone, text) in logs {
            self.push_log(tone, text);
        }
        if let Some(info) = finished {
            self.job = None;
            let summary = if info.cancelled {
                format!(
                    "已取消：共 {} 个，生成 {}，跳过 {}，失败 {}",
                    info.total, info.created, info.skipped, info.failed
                )
            } else {
                format!(
                    "处理完成：共 {} 个，生成 {}，跳过 {}，失败 {}，用时 {:.1}s",
                    info.total,
                    info.created,
                    info.skipped,
                    info.failed,
                    info.elapsed_ms as f64 / 1000.0
                )
            };
            let tone = if info.failed > 0 {
                Tone::Error
            } else if info.created > 0 {
                Tone::Success
            } else {
                Tone::Muted
            };
            self.push_log(tone, summary);
        }
    }

    fn start_job(&mut self, kind: JobKind, waker: cpui::Waker) {
        if self.job.is_some() {
            return;
        }
        let (paths, password) = match kind {
            JobKind::Remove => (self.remove_sel.clone(), String::new()),
            JobKind::Protect => {
                if self.protect_pw.is_empty() {
                    self.pw_error = true;
                    self.push_log(Tone::Error, "请输入限制密码后再开始。");
                    return;
                }
                (self.protect_sel.clone(), self.protect_pw.clone())
            }
        };
        if paths.is_empty() {
            self.push_log(Tone::Muted, "请先选择或拖入文件/文件夹。");
            return;
        }
        self.pw_error = false;
        let (rx, cancel) = worker::spawn(kind, paths, password, waker);
        self.job = Some(RunningJob {
            kind,
            rx,
            cancel,
            total: 0,
            done: 0,
            created: 0,
            skipped: 0,
            failed: 0,
        });
        let label = match kind {
            JobKind::Remove => "开始移除限制密码",
            JobKind::Protect => "开始设置限制密码",
        };
        logging::info(format_args!("{label}"));
        self.push_log(Tone::Info, format!("{label}…"));
    }

    fn cancel_job(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Relaxed);
            self.push_log(Tone::Muted, "正在取消，当前文件完成后停止…");
        }
    }

    fn poll_dialogs(&mut self, ui: &Ui<'_>) {
        const KEYS: [(&str, Tab); 4] = [
            (DIALOG_REMOVE_FILES, Tab::Remove),
            (DIALOG_REMOVE_FOLDER, Tab::Remove),
            (DIALOG_PROTECT_FILES, Tab::Protect),
            (DIALOG_PROTECT_FOLDER, Tab::Protect),
        ];
        for (key, tab) in KEYS {
            let Some(outcome) = ui.file_dialog_outcome(key) else {
                continue;
            };
            match outcome {
                FileDialogOutcome::Chosen(paths) => {
                    let paths = paths.to_vec();
                    let added = self.add_paths_to(paths, tab);
                    if added > 0 {
                        self.push_log(Tone::Info, format!("已添加 {added} 个路径到列表。"));
                    }
                }
                FileDialogOutcome::Cancelled => {}
                FileDialogOutcome::Unavailable => {
                    self.push_log(Tone::Error, "无法打开系统文件选择框，请改用拖拽方式。");
                }
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------------ title bar

    fn title_bar(&mut self, ui: &mut Ui<'_>) {
        enum WinAction {
            None,
            Menu(f32, f32),
            Minimize,
            ToggleMaximize,
            Close,
        }
        let theme = ui.theme();
        let focused = ui.window_focused();
        let maximized = ui.window_maximized();
        let icon = self.app_icon.clone();
        let mut action = WinAction::None;
        ui.row()
            .w_fill()
            .h(40)
            .px(8)
            .gap(4)
            .items_center()
            .bg(theme.surface)
            .drag_window()
            .children(|ui| {
                let mut app_btn = ui.button("").icon_only().ghost().small().tab_stop(false);
                app_btn = match &icon {
                    Some(bitmap) => app_btn.icon(bitmap),
                    None => app_btn.icon(IconName::FileLock),
                };
                let app_btn = app_btn.tooltip("窗口菜单").response();
                if app_btn.clicked() {
                    let rect = app_btn.rect();
                    action = WinAction::Menu(rect.x, rect.bottom());
                }
                ui.text("PDFRePWD")
                    .font_semibold()
                    .when(!focused, |t| t.muted());
                ui.text(format_args!("v{}", env!("CARGO_PKG_VERSION")))
                    .text_sm()
                    .when(!focused, |t| t.muted());
                ui.spacer();
                if ui
                    .button("")
                    .icon(IconName::Minus)
                    .icon_only()
                    .ghost()
                    .tab_stop(false)
                    .tooltip("最小化")
                    .clicked()
                {
                    action = WinAction::Minimize;
                }
                let (max_icon, max_tip) = if maximized {
                    (IconName::WindowRestore, "还原")
                } else {
                    (IconName::WindowMaximize, "最大化")
                };
                if ui
                    .button("")
                    .icon(max_icon)
                    .icon_only()
                    .ghost()
                    .tab_stop(false)
                    .maximize_button()
                    .tooltip(max_tip)
                    .clicked()
                {
                    action = WinAction::ToggleMaximize;
                }
                if ui
                    .button("")
                    .icon(IconName::Close)
                    .icon_only()
                    .ghost()
                    .tab_stop(false)
                    .tooltip("关闭")
                    .clicked()
                {
                    action = WinAction::Close;
                }
            });
        match action {
            WinAction::None => {}
            WinAction::Menu(x, y) => ui.show_window_menu(x, y),
            WinAction::Minimize => ui.minimize_window(),
            WinAction::ToggleMaximize => ui.set_window_maximized(!maximized),
            WinAction::Close => ui.request_close(),
        }
    }

    fn progress_ui(&mut self, ui: &mut Ui<'_>) {
        let Some(job) = &self.job else {
            return;
        };
        let theme = ui.theme();
        let text = if job.total == 0 {
            "正在扫描文件…".to_string()
        } else {
            format!(
                "正在处理：{} / {} · 生成 {} · 跳过 {} · 失败 {}",
                job.done, job.total, job.created, job.skipped, job.failed
            )
        };
        let frac = if job.total > 0 {
            Some((job.done as f64 / job.total as f64).clamp(0.0, 1.0))
        } else {
            None
        };
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.spinner();
            ui.text(text).text_sm().text_color(theme.foreground);
        });
        ui.progress(frac).w_fill();
    }

    fn log_ui(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        let mut open_logs = false;
        ui.column()
            .w_fill()
            .h_fill()
            .min_h(110)
            .gap(0)
            .rounded(8)
            .bg(theme.surface)
            .border(1, theme.border)
            .overflow_hidden()
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .px(10)
                    .pt(8)
                    .pb(4)
                    .items_center()
                    .gap(6)
                    .children(|ui| {
                        ui.icon(IconName::List)
                            .size(14)
                            .text_color(theme.muted_foreground);
                        ui.text("处理日志").text_sm().font_semibold();
                        ui.spacer();
                        if ui
                            .button("打开日志目录")
                            .icon(IconName::FolderOpen)
                            .link()
                            .small()
                            .clicked()
                        {
                            open_logs = true;
                        }
                    });
                ui.scroll()
                    .w_fill()
                    .h_fill()
                    .px(10)
                    .pb(8)
                    .gap(2)
                    .stick_to_end()
                    .children(|ui| {
                        if self.log.is_empty() {
                            ui.text("处理结果与错误信息会显示在这里。").text_sm().muted();
                        } else {
                            for line in &self.log {
                                let color = match line.tone {
                                    Tone::Info => theme.foreground,
                                    Tone::Muted => theme.muted_foreground,
                                    Tone::Success => theme.success,
                                    Tone::Error => theme.danger,
                                };
                                ui.text(&line.text)
                                    .text_sm()
                                    .text_color(color)
                                    .selectable();
                            }
                        }
                    });
            });
        if open_logs {
            platform::open_folder(&logging::log_dir());
        }
    }

    // ------------------------------------------------------------------ tabs

    fn remove_tab(&mut self, ui: &mut Ui<'_>) {
        let busy = self.job.is_some();
        ui.column()
            .w_fill()
            .h_fill()
            .px(18)
            .pt(10)
            .pb(14)
            .gap(10)
            .children(|ui| {
                selection_ui(
                    ui,
                    &mut self.remove_sel,
                    busy,
                    DIALOG_REMOVE_FILES,
                    DIALOG_REMOVE_FOLDER,
                );
                let theme = ui.theme();
                ui.text("仅移除“限制编辑”密码（无需打开密码）；结果保存在源目录，文件名追加 _removepwd。")
                    .text_sm()
                    .text_color(theme.muted_foreground);
                let mut start = false;
                let mut cancel = false;
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    if ui
                        .button("开始处理")
                        .icon(IconName::ShieldCheck)
                        .primary()
                        .disabled(busy || self.remove_sel.is_empty())
                        .loading(busy)
                        .clicked()
                    {
                        start = true;
                    }
                    if busy && ui.button("取消").icon(IconName::Close).outline().clicked() {
                        cancel = true;
                    }
                });
                self.progress_ui(ui);
                self.log_ui(ui);
                if start {
                    let waker = ui.waker();
                    self.start_job(JobKind::Remove, waker);
                }
                if cancel {
                    self.cancel_job();
                }
            });
    }

    fn protect_tab(&mut self, ui: &mut Ui<'_>) {
        let busy = self.job.is_some();
        ui.column()
            .w_fill()
            .h_fill()
            .px(18)
            .pt(10)
            .pb(14)
            .gap(10)
            .children(|ui| {
                selection_ui(
                    ui,
                    &mut self.protect_sel,
                    busy,
                    DIALOG_PROTECT_FILES,
                    DIALOG_PROTECT_FOLDER,
                );
                let theme = ui.theme();
                ui.column()
                    .w_fill()
                    .gap(6)
                    .rounded(8)
                    .bg(theme.surface)
                    .border(1, theme.border)
                    .p(10)
                    .children(|ui| {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text("限制编辑密码").font_medium();
                            let changed = ui
                                .text_input(&mut self.protect_pw)
                                .password()
                                .revealable()
                                .placeholder("输入限制密码")
                                .w(280)
                                .disabled(busy)
                                .changed();
                            if changed {
                                self.pw_error = false;
                            }
                            if ui
                                .button("清空")
                                .ghost()
                                .small()
                                .disabled(busy || self.protect_pw.is_empty())
                                .clicked()
                            {
                                self.protect_pw.clear();
                                self.pw_error = false;
                            }
                        });
                        if self.pw_error {
                            ui.text("请输入限制密码后再开始。")
                                .text_sm()
                                .text_color(theme.danger);
                        } else {
                            ui.text("为文档设置限制编辑密码（打开文档无需密码）；结果保存在源目录，文件名追加 _protected。PDF 使用 AES-256 加密，仅允许打印与复制。")
                                .text_sm()
                                .text_color(theme.muted_foreground);
                        }
                    });
                let mut start = false;
                let mut cancel = false;
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    if ui
                        .button("开始加密")
                        .icon(IconName::Lock)
                        .primary()
                        .disabled(busy || self.protect_sel.is_empty())
                        .loading(busy)
                        .clicked()
                    {
                        start = true;
                    }
                    if busy && ui.button("取消").icon(IconName::Close).outline().clicked() {
                        cancel = true;
                    }
                });
                self.progress_ui(ui);
                self.log_ui(ui);
                if start {
                    let waker = ui.waker();
                    self.start_job(JobKind::Protect, waker);
                }
                if cancel {
                    self.cancel_job();
                }
            });
    }

    fn about_tab(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        let icon = self.app_icon.clone();
        let mut open_logs = false;
        let mut open_repo = false;
        let mut ctx_new = self.context_menu;
        let mut ctx_changed = false;
        ui.column()
            .w_fill()
            .h_fill()
            .px(18)
            .pt(10)
            .pb(14)
            .gap(10)
            .children(|ui| {
                ui.row().w_fill().gap(14).items_center().children(|ui| {
                    if let Some(icon) = &icon {
                        ui.image(icon).size(64, 64);
                    }
                    ui.column().gap(3).children(|ui| {
                        ui.heading("PDFRePWD");
                        ui.text(format_args!(
                            "版本 {} · Rust + CPUI",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .text_sm()
                        .muted();
                        ui.text("批量移除或设置 PDF、Word、Excel、PowerPoint 文档的限制编辑密码").muted();
                    });
                });
                ui.separator();
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text("功能特性").font_semibold();
                    for line in [
                        "支持 PDF (.pdf)、Word (.docx)、Excel (.xlsx)、PowerPoint (.pptx)",
                        "拖拽文件/文件夹，或通过【选择文件】【选择文件夹】浏览添加；文件夹递归扫描",
                        "逐个文件显示处理结果，支持中途取消；日志同时写入本地日志文件",
                        "移除限制输出 _removepwd 文件；设置限制输出 _protected 文件，均保存在源目录",
                        "可注册资源管理器右键菜单（仅当前用户），右键即可自动处理",
                        "无边框窗口与自绘标题栏：最小化 / 最大化 / 还原 / 关闭，支持系统窗口菜单",
                    ] {
                        ui.row().gap(6).items_start().children(|ui| {
                            ui.icon(IconName::Check).size(14).text_color(theme.success);
                            ui.text(line).text_sm();
                        });
                    }
                });
                ui.column()
                    .w_fill()
                    .gap(8)
                    .rounded(8)
                    .bg(theme.surface)
                    .border(1, theme.border)
                    .p(12)
                    .children(|ui| {
                        ui.text("系统集成").font_semibold();
                        if ui
                            .checkbox(
                                &mut ctx_new,
                                "添加资源管理器右键菜单（右键支持的文件或文件夹 → 使用 PDFRePWD 移除限制密码）",
                            )
                            .changed()
                        {
                            ctx_changed = true;
                        }
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            if ui
                                .button("打开日志目录")
                                .icon(IconName::FolderOpen)
                                .outline()
                                .small()
                                .clicked()
                            {
                                open_logs = true;
                            }
                            if ui
                                .button("GitHub 仓库")
                                .icon(IconName::ExternalLink)
                                .outline()
                                .small()
                                .clicked()
                            {
                                open_repo = true;
                            }
                            ui.spacer();
                            ui.text(format_args!("日志：{}", logging::log_file().display()))
                                .text_sm()
                                .muted();
                        });
                        if let Some(msg) = &self.context_message {
                            ui.text(msg).text_sm().text_color(theme.muted_foreground);
                        }
                    });
                ui.text(format_args!("Copyright © 2026 brovast · 仓库：{REPO_URL}"))
                    .text_sm()
                    .muted();
            });
        if ctx_changed {
            match context_menu::set_registered(ctx_new) {
                Ok(()) => {
                    self.context_menu = ctx_new;
                    let msg = if ctx_new {
                        "已添加资源管理器右键菜单。"
                    } else {
                        "已移除资源管理器右键菜单。"
                    };
                    self.context_message = Some(msg.to_string());
                    self.push_log(Tone::Info, msg);
                    logging::info(format_args!("{msg}"));
                }
                Err(err) => {
                    self.context_menu = context_menu::is_registered();
                    let msg = format!("右键菜单设置失败：{err}");
                    self.context_message = Some(msg.clone());
                    self.push_log(Tone::Error, msg.clone());
                    logging::error(format_args!("{msg}"));
                }
            }
        }
        if open_logs {
            platform::open_folder(&logging::log_dir());
        }
        if open_repo {
            platform::open_url(REPO_URL);
        }
    }
}

impl App for PdfRepwdApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if !self.initialized {
            self.initialized = true;
            self.context_menu = context_menu::is_registered();
            logging::info(format_args!(
                "窗口已创建，图标：{}，右键菜单：{}",
                if self.app_icon.is_some() { "已加载" } else { "缺失" },
                if self.context_menu { "已注册" } else { "未注册" }
            ));
        }
        self.poll_job();
        self.poll_dialogs(ui);

        let dropped: Vec<PathBuf> = ui.dropped_files().to_vec();
        if !dropped.is_empty() {
            if self.job.is_some() {
                self.push_log(Tone::Muted, "正在处理中，暂不接受新文件，请等待完成或取消。");
            } else {
                let tab = if self.tab == Tab::Protect {
                    Tab::Protect
                } else {
                    Tab::Remove
                };
                if self.tab == Tab::About {
                    self.tab = Tab::Remove;
                }
                let added = self.add_paths_to(dropped, tab);
                if added > 0 {
                    self.push_log(Tone::Info, format!("已拖入并添加 {added} 个路径。"));
                }
            }
        }

        if self.job.is_none() && !self.incoming.is_empty() {
            let paths = std::mem::take(&mut self.incoming);
            let valid: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
            if !valid.is_empty() {
                self.tab = Tab::Remove;
                self.remove_sel = valid;
                self.push_log(
                    Tone::Info,
                    "收到命令行/右键菜单请求，自动开始移除限制密码…",
                );
                let waker = ui.waker();
                self.start_job(JobKind::Remove, waker);
            }
        }

        let theme = ui.theme();
        ui.column()
            .w_fill()
            .h_fill()
            .bg(theme.background)
            .gap(0)
            .children(|ui| {
                self.title_bar(ui);
                ui.row().w_fill().px(16).pt(8).children(|ui| {
                    ui.tabs(&mut self.tab, &TABS);
                });
                match self.tab {
                    Tab::Remove => self.remove_tab(ui),
                    Tab::Protect => self.protect_tab(ui),
                    Tab::About => self.about_tab(ui),
                }
            });
    }

    fn update(&mut self, app: &mut AppControl<'_>) {
        if let Some(instance) = &self.instance {
            instance.wake_with(app.waker());
            let mut found: Vec<PathBuf> = Vec::new();
            for activation in instance.activations() {
                let token = activation.activation_token().map(|s| s.to_owned());
                app.focus_window_with_token(Window::MAIN, token.as_deref());
                for arg in activation.args() {
                    let path = activation.cwd().join(arg);
                    if path.exists() {
                        found.push(path);
                    }
                }
            }
            if !found.is_empty() {
                logging::info(format_args!("收到后续启动请求：{:?}", found));
                self.incoming.extend(found);
            }
        }
        // With the main window closed there is nothing left to do: release the single-instance
        // pipe and exit instead of lingering as a background process.
        if app.windows().is_empty() {
            app.quit();
        }
    }
}

// ---------------------------------------------------------------------- shared widgets

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn selection_ui(
    ui: &mut Ui<'_>,
    sel: &mut Vec<PathBuf>,
    busy: bool,
    files_key: &'static str,
    folder_key: &'static str,
) {
    let theme = ui.theme();
    let hovering = ui.files_hovering();
    let border_color = if hovering { theme.accent } else { theme.border };
    let mut zone = ui
        .column()
        .w_fill()
        .h(84)
        .items_center()
        .justify_center()
        .gap(4)
        .rounded(10)
        .border(2, border_color);
    if !hovering {
        zone = zone.border_dashed();
    }
    zone.bg(if hovering {
        theme.accent.alpha(0.08)
    } else {
        theme.muted.alpha(0.30)
    })
    .children(|ui| {
        ui.row().gap(8).items_center().children(|ui| {
            ui.icon(IconName::Upload)
                .size(20)
                .text_color(if hovering {
                    theme.accent
                } else {
                    theme.muted_foreground
                });
            ui.text("将文件或文件夹拖到这里").font_medium();
        });
        ui.text("支持 PDF / Word (.docx) / Excel (.xlsx) / PowerPoint (.pptx)")
            .text_sm()
            .muted();
    });

    ui.row().w_fill().gap(8).items_center().children(|ui| {
        if ui
            .button("选择文件")
            .icon(IconName::FilePlus)
            .outline()
            .disabled(busy)
            .clicked()
        {
            let dialog = FileDialog::open_files()
                .title("选择要处理的文档")
                .filter("支持的文档", &["pdf", "docx", "xlsx", "pptx"])
                .filter("PDF 文档", &["pdf"])
                .filter("Word 文档", &["docx"])
                .filter("Excel 工作簿", &["xlsx"])
                .filter("PowerPoint 演示文稿", &["pptx"]);
            ui.show_file_dialog(files_key, dialog);
        }
        if ui
            .button("选择文件夹")
            .icon(IconName::FolderOpen)
            .outline()
            .disabled(busy)
            .clicked()
        {
            let dialog = FileDialog::open_folder().title("选择文件夹（包含子文件夹）");
            ui.show_file_dialog(folder_key, dialog);
        }
        ui.spacer();
        if ui
            .button("清空列表")
            .icon(IconName::Trash)
            .ghost()
            .disabled(busy || sel.is_empty())
            .clicked()
        {
            sel.clear();
        }
    });

    ui.row().w_fill().items_center().children(|ui| {
        ui.text(format_args!("待处理列表（{} 项）", sel.len()))
            .text_sm()
            .font_medium();
        ui.spacer();
        ui.text("文件夹会递归扫描子目录").text_sm().muted();
    });

    let mut remove_at: Option<usize> = None;
    ui.column()
        .w_fill()
        .gap(2)
        .rounded(8)
        .bg(theme.surface)
        .border(1, theme.border)
        .p(6)
        .children(|ui| {
            if sel.is_empty() {
                ui.text("尚未选择任何文件或文件夹").text_sm().muted();
            } else {
                ui.scroll().w_fill().h(70).gap(1).children(|ui| {
                    for (index, path) in sel.iter().enumerate() {
                        ui.key(index, |ui| {
                            ui.row().w_fill().items_center().gap(6).children(|ui| {
                                let is_dir = path.is_dir();
                                ui.icon(if is_dir {
                                    IconName::Folder
                                } else {
                                    IconName::FileText
                                })
                                .size(14)
                                .text_color(theme.muted_foreground);
                                ui.text(display_name(path)).text_sm();
                                if let Some(parent) = path.parent() {
                                    ui.text(format_args!("— {}", parent.display()))
                                        .text_sm()
                                        .text_color(theme.muted_foreground)
                                        .truncate();
                                }
                                ui.spacer();
                                if ui
                                    .button("")
                                    .icon(IconName::Close)
                                    .icon_only()
                                    .ghost()
                                    .small()
                                    .tab_stop(false)
                                    .tooltip("从列表移除")
                                    .disabled(busy)
                                    .clicked()
                                {
                                    remove_at = Some(index);
                                }
                            });
                        });
                    }
                });
            }
        });
    if let Some(index) = remove_at {
        if index < sel.len() {
            sel.remove(index);
        }
    }

    if sel.is_empty() && !busy {
        ui.text("可以拖入多个文件，或拖入文件夹批量处理。")
            .text_sm()
            .muted();
    }
}