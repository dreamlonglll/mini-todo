//! 桌面端应用内更新服务：
//!
//! - 维护全局 [`Updater`] 状态机（供版本更新弹窗、标题栏、设置页共享；关闭弹窗不丢失下载进度与就绪状态）
//! - 升级日志优先拉取目标 tag 下的 `pc-gpui/crates/app/assets/changelog.md`（GitHub Raw 主源 + jsDelivr 镜像回退），
//!   按 `(当前版本, 最新版本]` 聚合精简日志；失败或区间为空时自动回退到 GitHub Release 的 `body`
//! - Windows 支持「下载更新 → SHA-256 完整性校验 → 重启并更新（静默升级后自动重启）」：
//!   - 安装版（当前 exe 位于 `HKCU\...\Uninstall\mini-todo` 记录的安装目录内且同目录存在 `uninstall.exe`）：
//!     下载 `mini-todo_<ver>_x64-setup.exe`，校验后以 `/S` 静默升级并重启
//!   - 便携版：下载 `mini-todo_<ver>_x64-portable.zip`，校验并解包新 `mini-todo.exe`，退出后原子替换并重启
//! - macOS / Linux 不启用应用内静默更新（仅保留「前往下载」手动获取）

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use gpui_kit::{App, AppContext as _, Entity, Global};
use mini_todo_core::db::paths;
#[cfg(windows)]
use mini_todo_core::services::http::{
    DownloadError, download_file_with_sha256, get_text_trusted, sha256_file,
};
use mini_todo_core::services::http::{get_text, is_trusted_github_url};

use crate::services::changelog::{self, Section};
use crate::services::update_check::{ReleaseAsset, UpdateRelease};
use crate::state::{APP_VERSION, GITHUB_OWNER, GITHUB_REPO};
use crate::util::version::compare_versions;
#[cfg(windows)]
use crate::windows::unsaved;

/// 更新包下载上限（256 MiB，防止异常/恶意响应撑爆磁盘）
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_PACKAGE_BYTES: u64 = 256 * 1024 * 1024;
/// 解压后的单个可执行文件上限（256 MiB）
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_EXTRACTED_EXE_BYTES: u64 = 256 * 1024 * 1024;
#[cfg_attr(not(windows), allow(dead_code))]
const MAIN_EXE_NAME: &str = "mini-todo.exe";

/// Windows 安装形态
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsInstallKind {
    /// NSIS 安装版
    Installed,
    /// 便携版（独立 `mini-todo.exe`）
    Portable,
}

impl WindowsInstallKind {
    pub fn label(self) -> &'static str {
        match self {
            WindowsInstallKind::Installed => "安装版",
            WindowsInstallKind::Portable => "便携版",
        }
    }
}

/// 版本更新弹窗展示的升级日志
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseNotes {
    /// 目标 tag 下 `assets/changelog.md` 解析出的 `(当前版本, 最新版本]` 段落（从新到旧）
    Sections(Vec<Section>),
    /// 回退：GitHub Release 的 Markdown 发布说明
    ReleaseBody(String),
    /// 两边都没有内容
    Empty,
}

/// 升级日志加载状态
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ReleaseNotesState {
    #[default]
    Idle,
    Loading,
    Loaded(ReleaseNotes),
}

/// 应用内下载与更新阶段
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdatePhase {
    /// 尚未下载
    #[default]
    Idle,
    /// 正在流式下载更新包
    Downloading { downloaded: u64, total: Option<u64> },
    /// 正在校验 SHA-256（便携版同时解包 `mini-todo.exe`）
    Verifying,
    /// 更新包已就绪，等待用户点击「重启并更新」
    ReadyToInstall,
    /// 正在退出并拉起静默更新
    Installing,
    /// 下载或静默更新失败
    Error(String),
}

/// 已下载并校验通过的本地更新载荷
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum StagedUpdate {
    Installed {
        installer_path: PathBuf,
        expected_sha256: String,
        expected_size: u64,
    },
    Portable {
        staged_exe_path: PathBuf,
        staged_sha256: String,
        zip_path: PathBuf,
        target_exe: PathBuf,
    },
}

/// 全局更新控制器
pub struct Updater {
    release: Option<UpdateRelease>,
    notes: ReleaseNotesState,
    notes_loaded_tag: Option<String>,
    notes_in_flight_tag: Option<String>,
    install_kind: Option<WindowsInstallKind>,
    matched_asset: Option<ReleaseAsset>,
    #[cfg_attr(not(windows), allow(dead_code))]
    checksums_asset: Option<ReleaseAsset>,
    phase: UpdatePhase,
    #[cfg_attr(not(windows), allow(dead_code))]
    staged: Option<StagedUpdate>,
    cancel_flag: Option<Arc<AtomicBool>>,
}

struct UpdaterGlobal(Entity<Updater>);
impl Global for UpdaterGlobal {}

impl Updater {
    fn new() -> Self {
        Self {
            release: None,
            notes: ReleaseNotesState::Idle,
            notes_loaded_tag: None,
            notes_in_flight_tag: None,
            install_kind: None,
            matched_asset: None,
            checksums_asset: None,
            phase: UpdatePhase::Idle,
            staged: None,
            cancel_flag: None,
        }
    }

    /// 启动时初始化全局更新控制器，并后台清理已过期或中断残留的更新临时文件
    pub fn init(cx: &mut App) -> Entity<Updater> {
        let entity = cx.new(|_| Updater::new());
        cx.set_global(UpdaterGlobal(entity.clone()));
        cx.background_executor()
            .spawn(async {
                cleanup_stale_updates(APP_VERSION);
            })
            .detach();
        entity
    }

    pub fn global(cx: &App) -> Entity<Updater> {
        cx.global::<UpdaterGlobal>().0.clone()
    }

    pub fn release(&self) -> Option<&UpdateRelease> {
        self.release.as_ref()
    }

    pub fn notes(&self) -> &ReleaseNotesState {
        &self.notes
    }

    pub fn install_kind(&self) -> Option<WindowsInstallKind> {
        self.install_kind
    }

    pub fn matched_asset(&self) -> Option<&ReleaseAsset> {
        self.matched_asset.as_ref()
    }

    pub fn phase(&self) -> &UpdatePhase {
        &self.phase
    }

    /// 当前平台是否支持应用内静默更新（仅 Windows）
    pub fn supports_self_update(&self) -> bool {
        self.install_kind.is_some()
    }

    /// 当前是否具备可直接下载的适配更新包
    pub fn can_download(&self) -> bool {
        self.install_kind.is_some() && self.matched_asset.is_some()
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self.phase,
            UpdatePhase::Downloading { .. } | UpdatePhase::Verifying | UpdatePhase::Installing
        )
    }

    /// 记录版本检查发现的最新正式版，匹配当前平台资产并预热拉取远端 `changelog.md`
    pub fn set_release(release: UpdateRelease, cx: &mut App) {
        let entity = Self::global(cx);
        let should_fetch_notes = entity.update(cx, |this, cx| {
            let same_tag = this
                .release
                .as_ref()
                .is_some_and(|cur| cur.tag_name == release.tag_name);

            // 下载 / 校验 / 安装进行中不打断当前状态
            if this.is_busy() && !same_tag {
                log::info!(
                    "[update] 正在执行更新任务，暂不切换到新版本 {}",
                    release.tag_name
                );
                return false;
            }

            let allow_localhost = debug_allow_localhost();
            let install_kind = detect_platform_install_kind();
            let matched_asset = install_kind.and_then(|kind| {
                select_windows_asset(&release.assets, &release.version, kind, allow_localhost)
            });
            let checksums_asset = find_checksums_asset(&release.assets, allow_localhost);

            this.install_kind = install_kind;
            this.matched_asset = matched_asset;
            this.checksums_asset = checksums_asset;

            if !same_tag {
                this.phase = UpdatePhase::Idle;
                this.staged = None;
                this.cancel_flag = None;
                this.notes = ReleaseNotesState::Idle;
                this.notes_loaded_tag = None;
                this.notes_in_flight_tag = None;
            }

            if release.is_debug_override {
                this.notes = ReleaseNotesState::Loaded(debug_release_notes(&release.version));
                this.notes_loaded_tag = Some(release.tag_name.clone());
                this.notes_in_flight_tag = None;
            }

            this.release = Some(release);
            cx.notify();

            !this.release.as_ref().is_some_and(|r| r.is_debug_override)
                && this.notes_loaded_tag.as_deref()
                    != this.release.as_ref().map(|r| r.tag_name.as_str())
        });

        if should_fetch_notes {
            Self::ensure_notes_loaded(cx);
        }
    }

    /// 确保当前待更新版本的升级日志已开始加载（单飞去重）
    pub fn ensure_notes_loaded(cx: &mut App) {
        let entity = Self::global(cx);
        let req = entity.update(cx, |this, cx| {
            let release = this.release.as_ref()?;
            if release.is_debug_override {
                if !matches!(this.notes, ReleaseNotesState::Loaded(_)) {
                    this.notes = ReleaseNotesState::Loaded(debug_release_notes(&release.version));
                    this.notes_loaded_tag = Some(release.tag_name.clone());
                    cx.notify();
                }
                return None;
            }
            if this.notes_loaded_tag.as_deref() == Some(release.tag_name.as_str())
                || this.notes_in_flight_tag.as_deref() == Some(release.tag_name.as_str())
            {
                return None;
            }
            this.notes = ReleaseNotesState::Loading;
            this.notes_in_flight_tag = Some(release.tag_name.clone());
            cx.notify();
            Some((
                release.tag_name.clone(),
                release.version.clone(),
                release.body.clone(),
            ))
        });

        let Some((tag, target_version, fallback_body)) = req else {
            return;
        };

        let tag_for_task = tag.clone();
        let task = crate::db::spawn_io(cx, "update-notes", move || {
            Ok(fetch_release_notes(
                &tag_for_task,
                APP_VERSION,
                &target_version,
                &fallback_body,
            ))
        });
        let weak = entity.downgrade();
        cx.spawn(async move |cx| {
            let notes = match task.await {
                Ok(notes) => notes,
                Err(e) => {
                    log::warn!("[update] 获取升级日志线程异常: {e}");
                    ReleaseNotes::Empty
                }
            };
            let _ = weak.update(cx, |this, cx| {
                if this.notes_in_flight_tag.as_deref() == Some(tag.as_str()) {
                    this.notes_in_flight_tag = None;
                }
                if this.release.as_ref().is_some_and(|r| r.tag_name == tag) {
                    this.notes = ReleaseNotesState::Loaded(notes);
                    this.notes_loaded_tag = Some(tag);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 开始下载并校验适配当前 Windows 环境的更新包
    pub fn start_download(cx: &mut App) {
        #[cfg(not(windows))]
        {
            let _ = cx;
        }
        #[cfg(windows)]
        {
            let entity = Self::global(cx);
            let job = entity.update(cx, |this, cx| {
                if this.is_busy() {
                    return None;
                }
                let release = this.release.clone()?;
                let kind = this.install_kind?;
                let Some(asset) = this.matched_asset.clone() else {
                    this.phase = UpdatePhase::Error(
                        "未找到适配本机的更新包，请点击「前往下载」手动获取".into(),
                    );
                    cx.notify();
                    return None;
                };
                let checksums_asset = this.checksums_asset.clone();
                let cancel = Arc::new(AtomicBool::new(false));
                this.cancel_flag = Some(cancel.clone());
                this.staged = None;
                this.phase = UpdatePhase::Downloading {
                    downloaded: 0,
                    total: (asset.size > 0).then_some(asset.size),
                };
                cx.notify();
                Some((release, kind, asset, checksums_asset, cancel))
            });

            let Some((release, kind, asset, checksums_asset, cancel)) = job else {
                return;
            };

            let (tx, rx) = async_channel::unbounded::<DownloadEvent>();
            let cancel_worker = cancel.clone();
            let tag = release.tag_name.clone();
            let spawned = std::thread::Builder::new()
                .name("update-download".into())
                .spawn(move || {
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        run_windows_download(
                            &release,
                            kind,
                            &asset,
                            checksums_asset.as_ref(),
                            &cancel_worker,
                            &tx,
                        )
                    }));
                    match outcome {
                        Ok(Ok(staged)) => {
                            let _ = tx.send_blocking(DownloadEvent::Ready(staged));
                        }
                        Ok(Err(DownloadError::Cancelled)) => {
                            let _ = tx.send_blocking(DownloadEvent::Cancelled);
                        }
                        Ok(Err(DownloadError::Failed(msg))) => {
                            let _ = tx.send_blocking(DownloadEvent::Failed(msg));
                        }
                        Err(_) => {
                            let _ = tx.send_blocking(DownloadEvent::Failed(
                                "下载更新线程异常中止，请重试".into(),
                            ));
                        }
                    }
                });

            if let Err(e) = spawned {
                entity.update(cx, |this, cx| {
                    this.cancel_flag = None;
                    this.phase = UpdatePhase::Error(format!("启动下载线程失败: {e}"));
                    cx.notify();
                });
                return;
            }

            let weak = entity.downgrade();
            cx.spawn(async move |cx| {
                while let Ok(ev) = rx.recv().await {
                    let done = matches!(
                        ev,
                        DownloadEvent::Ready(_)
                            | DownloadEvent::Cancelled
                            | DownloadEvent::Failed(_)
                    );
                    let _ = weak.update(cx, |this, cx| {
                        // 若版本已被替换，忽略过期任务事件
                        if !this.release.as_ref().is_some_and(|r| r.tag_name == tag) {
                            return;
                        }
                        match ev {
                            DownloadEvent::Progress { downloaded, total } => {
                                this.phase = UpdatePhase::Downloading { downloaded, total };
                            }
                            DownloadEvent::Verifying => {
                                this.phase = UpdatePhase::Verifying;
                            }
                            DownloadEvent::Ready(staged) => {
                                this.staged = Some(staged);
                                this.cancel_flag = None;
                                this.phase = UpdatePhase::ReadyToInstall;
                                log::info!("[update] 更新包下载并校验完成，等待用户重启并更新");
                            }
                            DownloadEvent::Cancelled => {
                                this.staged = None;
                                this.cancel_flag = None;
                                this.phase = UpdatePhase::Idle;
                                log::info!("[update] 用户取消了更新下载");
                            }
                            DownloadEvent::Failed(msg) => {
                                this.staged = None;
                                this.cancel_flag = None;
                                log::warn!("[update] 下载或校验更新失败: {msg}");
                                this.phase = UpdatePhase::Error(msg);
                            }
                        }
                        cx.notify();
                    });
                    if done {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// 取消正在进行的下载
    pub fn cancel_download(cx: &mut App) {
        let entity = Self::global(cx);
        entity.update(cx, |this, cx| {
            if let Some(flag) = &this.cancel_flag {
                flag.store(true, AtomicOrdering::Relaxed);
                cx.notify();
            }
        });
    }

    /// 「重启并更新」（仅 Windows）：有未保存的修改时先问；选「继续编辑」时更新包仍是就绪状态，可以再点
    pub fn restart_and_install(cx: &mut App) {
        #[cfg(not(windows))]
        {
            let _ = cx;
        }
        #[cfg(windows)]
        {
            if *Self::global(cx).read(cx).phase() == UpdatePhase::ReadyToInstall {
                unsaved::confirm_leave(cx, unsaved::Leave::Update, Self::install_and_quit);
            }
        }
    }

    /// 校验已下载的更新包、等待写库完成后静默升级并重启应用
    #[cfg(windows)]
    fn install_and_quit(cx: &mut App) {
        let entity = Self::global(cx);
        let staged = entity.update(cx, |this, cx| {
            if this.phase != UpdatePhase::ReadyToInstall {
                return None;
            }
            let staged = this.staged.clone()?;
            this.phase = UpdatePhase::Installing;
            cx.notify();
            Some(staged)
        });

        let Some(staged) = staged else {
            return;
        };

        let staged_for_verify = staged.clone();
        let verify_task = crate::db::spawn_io(cx, "update-reverify", move || {
            verify_staged_before_launch(&staged_for_verify)
        });

        let weak = entity.downgrade();
        cx.spawn(async move |cx| match verify_task.await {
            Ok(()) => {
                let weak_err = weak.clone();
                cx.update(move |cx| {
                    crate::db::wait_pending_then_quit(
                        cx,
                        move || spawn_windows_silent_update(&staged),
                        move |err, cx| {
                            log::error!("[update] 启动静默更新失败: {err}");
                            let _ = weak_err.update(cx, |this, cx| {
                                this.phase = UpdatePhase::Error(err);
                                cx.notify();
                            });
                        },
                    );
                });
            }
            Err(err) => {
                log::warn!("[update] 启动前复核更新包失败: {err}");
                let _ = weak.update(cx, |this, cx| {
                    this.staged = None;
                    this.phase = UpdatePhase::Error(err);
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

#[cfg(windows)]
enum DownloadEvent {
    Progress { downloaded: u64, total: Option<u64> },
    Verifying,
    Ready(StagedUpdate),
    Cancelled,
    Failed(String),
}

// ---------------------------------------------------------------------------
// 平台安装形态探测与资产选择（纯逻辑全平台编译并单测）
// ---------------------------------------------------------------------------

fn detect_platform_install_kind() -> Option<WindowsInstallKind> {
    #[cfg(windows)]
    {
        let installed_dir = mini_todo_core::services::update::read_windows_install_dir();
        let exe = std::env::current_exe().ok();
        let kind = match exe {
            Some(exe) => classify_windows_install_kind(&exe, installed_dir.as_deref()),
            None => WindowsInstallKind::Portable,
        };
        log::info!("[update] 当前 Windows 运行形态: {}", kind.label());
        Some(kind)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// 去掉 Windows 规范化路径的 `\\?\` 前缀，避免传递给外部进程 / PowerShell / NSIS 时出问题
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{stripped}"))
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

fn normalize_dir_for_compare(path: &Path) -> String {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let clean = strip_verbatim_prefix(&resolved);
    clean
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// 根据当前 exe 路径与注册表记录的 NSIS 安装目录（已验证含 `uninstall.exe`）区分安装版与便携版
pub fn classify_windows_install_kind(
    current_exe: &Path,
    installed_dir: Option<&Path>,
) -> WindowsInstallKind {
    let (Some(exe_dir), Some(installed_dir)) = (current_exe.parent(), installed_dir) else {
        return WindowsInstallKind::Portable;
    };
    if normalize_dir_for_compare(exe_dir) == normalize_dir_for_compare(installed_dir) {
        WindowsInstallKind::Installed
    } else {
        WindowsInstallKind::Portable
    }
}

/// 单层安全资产文件名（仅限 `[A-Za-z0-9._-]`、不含 `..`、以指定扩展名结尾）
pub fn is_safe_asset_name(name: &str, ext: &str) -> bool {
    !name.is_empty()
        && !name.contains("..")
        && name.len() <= 160
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && name
            .to_ascii_lowercase()
            .ends_with(&ext.to_ascii_lowercase())
}

/// 为当前 Windows 安装形态挑选对应的可信 GitHub 资产（安装版 → `*_x64-setup.exe`，便携版 → `*_x64-portable.zip`）
pub fn select_windows_asset(
    assets: &[ReleaseAsset],
    version: &str,
    kind: WindowsInstallKind,
    allow_insecure_localhost: bool,
) -> Option<ReleaseAsset> {
    let (ext, suffix, preferred) = match kind {
        WindowsInstallKind::Installed => (
            ".exe",
            "_x64-setup.exe",
            format!("mini-todo_{version}_x64-setup.exe"),
        ),
        WindowsInstallKind::Portable => (
            ".zip",
            "_x64-portable.zip",
            format!("mini-todo_{version}_x64-portable.zip"),
        ),
    };

    let candidates: Vec<&ReleaseAsset> = assets
        .iter()
        .filter(|a| {
            is_safe_asset_name(&a.name, ext)
                && a.name.to_ascii_lowercase().ends_with(suffix)
                && is_trusted_github_url(&a.download_url, allow_insecure_localhost)
        })
        .collect();

    if let Some(exact) = candidates
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(&preferred))
    {
        return Some((*exact).clone());
    }
    candidates.first().map(|a| (*a).clone())
}

/// 在 Release 资产列表中查找受信任的 `SHA256SUMS.txt`
pub fn find_checksums_asset(
    assets: &[ReleaseAsset],
    allow_insecure_localhost: bool,
) -> Option<ReleaseAsset> {
    assets
        .iter()
        .find(|a| {
            a.name.eq_ignore_ascii_case("SHA256SUMS.txt")
                && is_trusted_github_url(&a.download_url, allow_insecure_localhost)
        })
        .cloned()
}

/// 解析 GitHub API 资产 `digest` 字段（如 `"sha256:<64位hex>"`）
pub fn parse_asset_digest_sha256(digest: Option<&str>) -> Option<String> {
    let trimmed = digest?.trim();
    let rest = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))?;
    let hex = rest.trim();
    if is_sha256_hex(hex) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

/// 从 `SHA256SUMS.txt`（GNU `sha256sum` 格式）解析指定文件名的 SHA-256 小写十六进制摘要
pub fn parse_sha256_for_file(content: &str, file_name: &str) -> Option<String> {
    let target = file_name.trim();
    if target.is_empty() {
        return None;
    }
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let hash = parts.next()?.trim();
        let rest = parts.next()?.trim();
        if !is_sha256_hex(hash) {
            continue;
        }
        let entry = rest
            .strip_prefix('*')
            .unwrap_or(rest)
            .strip_prefix("./")
            .unwrap_or(rest.strip_prefix('*').unwrap_or(rest))
            .trim();
        if entry == target {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 综合核对资产 `digest` 与 `SHA256SUMS.txt` 中的期望摘要；缺失或不一致一律拒绝执行
pub fn reconcile_expected_sha256(
    from_digest: Option<String>,
    from_sums: Option<String>,
    has_sums_file: bool,
    asset_name: &str,
) -> Result<String, String> {
    if has_sums_file && from_sums.is_none() {
        return Err(format!(
            "SHA256SUMS.txt 中未找到 {asset_name} 的校验记录，请点击「前往下载」手动核对"
        ));
    }
    match (from_digest, from_sums) {
        (Some(d), Some(s)) if d != s => {
            Err("安装包校验和不一致，请点击「前往下载」手动核对".into())
        }
        (_, Some(s)) => Ok(s),
        (Some(d), None) => Ok(d),
        (None, None) => Err("该版本缺少 SHA-256 校验信息，请点击「前往下载」手动获取".into()),
    }
}

/// 字节数格式化（如 `24.5 MB`、`512 KB`）
pub fn format_byte_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let kb = bytes as f64 / 1024.0;
    if kb < 1024.0 {
        return if kb >= 100.0 {
            format!("{kb:.0} KB")
        } else {
            format!("{kb:.1} KB")
        };
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        return format!("{mb:.1} MB");
    }
    let gb = mb / 1024.0;
    format!("{gb:.2} GB")
}

// ---------------------------------------------------------------------------
// 升级日志拉取（assets/changelog.md 主源 + jsDelivr 镜像 + Release body 回退）
// ---------------------------------------------------------------------------

fn is_safe_tag_segment(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 64
        && !tag.contains("..")
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
}

/// 目标 tag 下 `assets/changelog.md` 的拉取候选地址（GitHub Raw 优先，jsDelivr 镜像回退）
pub fn remote_changelog_urls(tag: &str) -> Vec<String> {
    let tag = tag.trim();
    if !is_safe_tag_segment(tag) {
        return Vec::new();
    }
    vec![
        format!(
            "https://raw.githubusercontent.com/{GITHUB_OWNER}/{GITHUB_REPO}/{tag}/pc-gpui/crates/app/assets/changelog.md"
        ),
        format!(
            "https://cdn.jsdelivr.net/gh/{GITHUB_OWNER}/{GITHUB_REPO}@{tag}/pc-gpui/crates/app/assets/changelog.md"
        ),
    ]
}

fn resolve_notes_from_changelog(
    markdown: &str,
    current_version: &str,
    target_version: &str,
) -> Option<ReleaseNotes> {
    let parsed = changelog::parse(markdown);
    let sections = changelog::sections_between(&parsed, Some(current_version), target_version);
    if sections.is_empty() {
        None
    } else {
        Some(ReleaseNotes::Sections(sections))
    }
}

fn fallback_release_notes(fallback_body: &str) -> ReleaseNotes {
    let trimmed = fallback_body.trim();
    if trimmed.is_empty() {
        ReleaseNotes::Empty
    } else {
        ReleaseNotes::ReleaseBody(trimmed.to_string())
    }
}

/// 仅 debug 构建且显式设置了 `MINI_TODO_DEBUG_UPDATE_API_URL`（本机回环 E2E mock）时允许 `http://127.0.0.1`
fn debug_allow_localhost() -> bool {
    crate::services::update_check::debug_update_api_url().is_some()
}

/// 仅 debug 构建生效：覆盖远端 `changelog.md` 地址（本机回环 E2E 测试用；release 恒为 `None`）
fn debug_changelog_url() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        std::env::var("MINI_TODO_DEBUG_CHANGELOG_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| v.starts_with("http://127.0.0.1:") || v.starts_with("http://localhost:"))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// 优先拉取目标 tag 的 `assets/changelog.md` 并截取 `(current_version, target_version]`，
/// 失败或区间为空时回退到 GitHub Release 的 `body`
fn fetch_release_notes(
    tag: &str,
    current_version: &str,
    target_version: &str,
    fallback_body: &str,
) -> ReleaseNotes {
    let urls = match debug_changelog_url() {
        Some(url) => vec![url],
        None => remote_changelog_urls(tag),
    };
    for url in urls {
        match get_text(&url, None) {
            Ok(md) => {
                if let Some(notes) =
                    resolve_notes_from_changelog(&md, current_version, target_version)
                {
                    log::info!("[update] 已从远端 changelog.md 加载更新日志（{url}）");
                    return notes;
                }
                log::info!(
                    "[update] 远端 changelog.md 中未匹配到 ({current_version}, {target_version}] 的段落，回退到 Release 说明"
                );
                break;
            }
            Err(e) => {
                log::info!("[update] 拉取远端 changelog.md 失败（{url}）: {e}");
            }
        }
    }
    fallback_release_notes(fallback_body)
}

fn debug_release_notes(target_version: &str) -> ReleaseNotes {
    let mut body = String::from(
        "- 调试模式模拟的升级日志（未访问网络）\n- 新增应用内下载更新与重启静默升级功能",
    );
    if let Some(latest) = changelog::sections().first() {
        body = latest.body.clone();
    }
    ReleaseNotes::Sections(vec![Section {
        version: target_version.to_string(),
        date: Some("调试预览".to_string()),
        body,
    }])
}

// ---------------------------------------------------------------------------
// 缓存清理（启动时清理 .part 与 <= 当前版本的过期安装包）
// ---------------------------------------------------------------------------

/// 从更新缓存文件名提取版本号（`mini-todo_<ver>_...` 或 `<ver>-mini-todo.exe`）
pub fn extract_package_version(file_name: &str) -> Option<&str> {
    if let Some(rest) = file_name.strip_prefix("mini-todo_") {
        let ver = rest.split('_').next()?;
        return (!ver.is_empty()).then_some(ver);
    }
    if let Some(ver) = file_name.strip_suffix("-mini-todo.exe") {
        return (!ver.is_empty()).then_some(ver);
    }
    None
}

fn cleanup_stale_updates(current_version: &str) {
    // 清理便携版升级可能遗留的 .old / .new 文件
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        let raw = exe.to_string_lossy();
        let _ = std::fs::remove_file(format!("{raw}.old"));
        let _ = std::fs::remove_file(format!("{raw}.new"));
    }

    cleanup_updates_dir(&paths::updates_dir(), current_version);
}

fn cleanup_updates_dir(dir: &Path, current_version: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".part") {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        if let Some(ver) = extract_package_version(&name)
            && compare_versions(ver, current_version) != Ordering::Greater
        {
            let _ = std::fs::remove_file(&path);
        }
    }
}

// ---------------------------------------------------------------------------
// Windows 下载、校验与静默升级重启
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn resolve_expected_sha256_online(
    asset: &ReleaseAsset,
    checksums_asset: Option<&ReleaseAsset>,
    allow_localhost: bool,
) -> Result<String, String> {
    let from_digest = parse_asset_digest_sha256(asset.digest.as_deref());
    let (from_sums, has_sums_file) = match checksums_asset {
        Some(sums) => {
            let content = get_text_trusted(&sums.download_url, None, allow_localhost)
                .map_err(|e| format!("获取 SHA256SUMS.txt 失败: {e}"))?;
            (parse_sha256_for_file(&content, &asset.name), true)
        }
        None => (None, false),
    };
    reconcile_expected_sha256(from_digest, from_sums, has_sums_file, &asset.name)
}

#[cfg(windows)]
fn run_windows_download(
    release: &UpdateRelease,
    kind: WindowsInstallKind,
    asset: &ReleaseAsset,
    checksums_asset: Option<&ReleaseAsset>,
    cancel: &AtomicBool,
    tx: &async_channel::Sender<DownloadEvent>,
) -> Result<StagedUpdate, DownloadError> {
    if cancel.load(AtomicOrdering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }
    let allow_localhost = debug_allow_localhost();
    let expected_sha = resolve_expected_sha256_online(asset, checksums_asset, allow_localhost)
        .map_err(DownloadError::Failed)?;
    if cancel.load(AtomicOrdering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }

    let dir = paths::updates_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| DownloadError::Failed(format!("创建更新缓存目录失败: {e}")))?;
    let target_path = dir.join(&asset.name);
    let temp_path = dir.join(format!("{}.part", asset.name));

    let mut actual_size = asset.size;
    let mut reused = false;

    if target_path.is_file() {
        let _ = tx.send_blocking(DownloadEvent::Verifying);
        if let Ok((bytes, sha)) = sha256_file(&target_path)
            && sha == expected_sha
            && (asset.size == 0 || bytes == asset.size)
        {
            actual_size = bytes;
            reused = true;
            log::info!(
                "[update] 复用已校验通过的缓存更新包: {}",
                target_path.display()
            );
        } else {
            let _ = std::fs::remove_file(&target_path);
        }
    }

    if !reused {
        let fallback_total = (asset.size > 0).then_some(asset.size);
        let downloaded = download_file_with_sha256(
            &asset.download_url,
            &temp_path,
            MAX_PACKAGE_BYTES,
            cancel,
            allow_localhost,
            |received, total| {
                let _ = tx.send_blocking(DownloadEvent::Progress {
                    downloaded: received,
                    total: total.or(fallback_total),
                });
            },
        )?;
        if cancel.load(AtomicOrdering::Relaxed) {
            let _ = std::fs::remove_file(&temp_path);
            return Err(DownloadError::Cancelled);
        }

        let _ = tx.send_blocking(DownloadEvent::Verifying);
        if asset.size > 0 && downloaded.bytes != asset.size {
            let _ = std::fs::remove_file(&temp_path);
            return Err(DownloadError::Failed(format!(
                "更新包大小不匹配（实际 {}，预期 {}），请重试",
                format_byte_size(downloaded.bytes),
                format_byte_size(asset.size),
            )));
        }
        if downloaded.sha256_hex != expected_sha {
            let _ = std::fs::remove_file(&temp_path);
            return Err(DownloadError::Failed(
                "更新包完整性校验失败（SHA-256 不一致），请重试或点击「前往下载」".into(),
            ));
        }

        cleanup_cache_except(&dir, &format!("{}.part", asset.name));
        if target_path.exists() {
            let _ = std::fs::remove_file(&target_path);
        }
        std::fs::rename(&temp_path, &target_path)
            .map_err(|e| DownloadError::Failed(format!("保存更新包失败: {e}")))?;
        actual_size = downloaded.bytes;
    }

    match kind {
        WindowsInstallKind::Installed => Ok(StagedUpdate::Installed {
            installer_path: strip_verbatim_prefix(&target_path),
            expected_sha256: expected_sha,
            expected_size: actual_size,
        }),
        WindowsInstallKind::Portable => {
            let current_exe = std::env::current_exe()
                .map_err(|e| DownloadError::Failed(format!("获取当前程序路径失败: {e}")))?;
            let target_exe = strip_verbatim_prefix(&current_exe);
            let _ = tx.send_blocking(DownloadEvent::Verifying);
            let staged_exe = dir.join(format!("{}-{MAIN_EXE_NAME}", release.version));
            if staged_exe.exists() {
                let _ = std::fs::remove_file(&staged_exe);
            }
            mini_todo_core::services::update::extract_file_from_zip(
                &target_path,
                MAIN_EXE_NAME,
                &staged_exe,
                MAX_EXTRACTED_EXE_BYTES,
            )
            .map_err(DownloadError::Failed)?;
            let (_, staged_sha) = sha256_file(&staged_exe)
                .map_err(|e| DownloadError::Failed(format!("校验解压程序失败: {e}")))?;
            Ok(StagedUpdate::Portable {
                staged_exe_path: strip_verbatim_prefix(&staged_exe),
                staged_sha256: staged_sha,
                zip_path: strip_verbatim_prefix(&target_path),
                target_exe,
            })
        }
    }
}

#[cfg(windows)]
fn cleanup_cache_except(dir: &Path, keep_name: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == keep_name || name == "update.log" {
            continue;
        }
        let path = entry.path();
        if path.is_file() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(windows)]
fn verify_staged_before_launch(staged: &StagedUpdate) -> Result<(), String> {
    match staged {
        StagedUpdate::Installed {
            installer_path,
            expected_sha256,
            expected_size,
            ..
        } => {
            if !installer_path.is_file() {
                return Err("下载的安装包已被移除，请重新下载".into());
            }
            let (bytes, sha) = sha256_file(installer_path)
                .map_err(|e| format!("读取安装包失败，请重新下载: {e}"))?;
            if (*expected_size > 0 && bytes != *expected_size) || sha != *expected_sha256 {
                let _ = std::fs::remove_file(installer_path);
                return Err("安装包校验已失效，请重新下载".into());
            }
            Ok(())
        }
        StagedUpdate::Portable {
            staged_exe_path,
            staged_sha256,
            target_exe,
            ..
        } => {
            if !staged_exe_path.is_file() {
                return Err("已解压的更新程序丢失，请重新下载".into());
            }
            let (_, sha) = sha256_file(staged_exe_path)
                .map_err(|e| format!("读取更新程序失败，请重新下载: {e}"))?;
            if sha != *staged_sha256 {
                let _ = std::fs::remove_file(staged_exe_path);
                return Err("更新程序校验已失效，请重新下载".into());
            }
            // 退出前先探测目标程序目录可写，避免只读目录退出后替换失败
            if let Some(dir) = target_exe.parent() {
                let probe = dir.join(format!(".mini-todo-upd-probe-{}.tmp", std::process::id()));
                std::fs::File::create(&probe).map_err(|_| {
                    "当前程序目录没有写入权限，无法自动替换更新，请点击「前往下载」手动更新"
                        .to_string()
                })?;
                let _ = std::fs::remove_file(&probe);
            }
            Ok(())
        }
    }
}

/// 便携版静默自更新内部参数（由旧进程拉起已校验解包的新版 `mini-todo.exe`，在 `main.rs` 最早拦截）
pub const APPLY_PORTABLE_ARG: &str = "--apply-update-portable";

/// 便携版静默替换命令行参数
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortableApplyArgs {
    pub parent_pid: u32,
    pub target_exe: PathBuf,
    pub zip_path: Option<PathBuf>,
    pub log_path: Option<PathBuf>,
}

/// 解析 `--apply-update-portable --parent-pid <pid> --target <path> [--zip <path>] [--log <path>]`
pub fn parse_apply_update_args(args: &[std::ffi::OsString]) -> Option<PortableApplyArgs> {
    if !args.iter().any(|a| a == APPLY_PORTABLE_ARG) {
        return None;
    }
    let mut parent_pid: Option<u32> = None;
    let mut target_exe: Option<PathBuf> = None;
    let mut zip_path: Option<PathBuf> = None;
    let mut log_path: Option<PathBuf> = None;

    let mut i = 1;
    while i < args.len() {
        let key = args[i].to_string_lossy();
        match key.as_ref() {
            "--parent-pid" => {
                if let Some(val) = args.get(i + 1) {
                    parent_pid = val.to_string_lossy().trim().parse().ok();
                    i += 2;
                    continue;
                }
            }
            "--target" => {
                if let Some(val) = args.get(i + 1) {
                    target_exe = Some(PathBuf::from(val));
                    i += 2;
                    continue;
                }
            }
            "--zip" => {
                if let Some(val) = args.get(i + 1) {
                    zip_path = Some(PathBuf::from(val));
                    i += 2;
                    continue;
                }
            }
            "--log" => {
                if let Some(val) = args.get(i + 1) {
                    log_path = Some(PathBuf::from(val));
                    i += 2;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }

    Some(PortableApplyArgs {
        parent_pid: parent_pid?,
        target_exe: target_exe?,
        zip_path,
        log_path,
    })
}

/// 在 `main.rs` 入口最前端调用：若当前进程是以 `--apply-update-portable` 拉起的更新器进程，
/// 则等待旧进程退出、原生原子替换原 `mini-todo.exe` 并重新启动新版本，完成后返回 `true` 让进程直接退出。
///
/// 全程纯原生 Win32 / Rust 文件操作，不经过 PowerShell 或 cmd，避免黑框与安全软件误报。
pub fn maybe_run_apply_update() -> bool {
    #[cfg(not(windows))]
    {
        false
    }
    #[cfg(windows)]
    {
        let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
        let Some(cfg) = parse_apply_update_args(&args) else {
            return false;
        };
        run_portable_apply_worker(&cfg);
        true
    }
}

fn append_update_log(log_path: Option<&Path>, msg: &str) {
    use std::io::Write as _;
    let Some(path) = log_path else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = writeln!(file, "[{ts}] {msg}");
    }
}

fn with_appended_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// 把已解压校验好的 `staged_exe` 原生原子替换到 `target_exe`（先复制到同卷 `.new`，失败回滚 `.old`）
pub fn apply_portable_swap(
    staged_exe: &Path,
    target_exe: &Path,
    zip_path: Option<&Path>,
    log_path: Option<&Path>,
) -> Result<(), String> {
    let tmp_new = with_appended_suffix(target_exe, ".new");
    let backup = with_appended_suffix(target_exe, ".old");

    std::fs::copy(staged_exe, &tmp_new).map_err(|e| format!("复制更新程序到目标目录失败: {e}"))?;

    let mut swapped = false;
    let mut last_err = String::new();
    for attempt in 0..25 {
        let _ = std::fs::remove_file(&backup);
        let moved_old = if target_exe.exists() {
            match std::fs::rename(target_exe, &backup) {
                Ok(()) => true,
                Err(e) => {
                    last_err = format!("移开旧程序失败: {e}");
                    append_update_log(
                        log_path,
                        &format!("portable swap retry {attempt}: {last_err}"),
                    );
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    continue;
                }
            }
        } else {
            false
        };

        match std::fs::rename(&tmp_new, target_exe) {
            Ok(()) => {
                swapped = true;
                break;
            }
            Err(e) => {
                last_err = format!("写入新程序失败: {e}");
                if moved_old {
                    let _ = std::fs::rename(&backup, target_exe);
                }
                append_update_log(
                    log_path,
                    &format!("portable swap retry {attempt}: {last_err}"),
                );
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }

    if swapped {
        append_update_log(log_path, "portable swap ok");
        let _ = std::fs::remove_file(&backup);
        if let Some(zip) = zip_path {
            let _ = std::fs::remove_file(zip);
        }
        Ok(())
    } else {
        let _ = std::fs::remove_file(&tmp_new);
        append_update_log(log_path, &format!("portable swap failed: {last_err}"));
        Err(last_err)
    }
}

#[cfg(windows)]
fn wait_for_parent_exit(parent_pid: u32, timeout_ms: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, parent_pid) {
            let _ = WaitForSingleObject(handle, timeout_ms);
            let _ = CloseHandle(handle);
        }
    }
}

#[cfg(windows)]
fn run_portable_apply_worker(cfg: &PortableApplyArgs) {
    use std::process::{Command, Stdio};

    let log = cfg.log_path.as_deref();
    append_update_log(log, &format!("start mode=portable pid={}", cfg.parent_pid));
    wait_for_parent_exit(cfg.parent_pid, 30_000);
    std::thread::sleep(std::time::Duration::from_millis(300));

    match std::env::current_exe() {
        Ok(self_exe) => {
            let staged = strip_verbatim_prefix(&self_exe);
            if let Err(e) =
                apply_portable_swap(&staged, &cfg.target_exe, cfg.zip_path.as_deref(), log)
            {
                append_update_log(log, &format!("error: {e}"));
            }
        }
        Err(e) => {
            append_update_log(log, &format!("error reading current_exe: {e}"));
        }
    }

    if cfg.target_exe.is_file() {
        append_update_log(log, &format!("launching: {}", cfg.target_exe.display()));
        let mut cmd = Command::new(&cfg.target_exe);
        if let Some(dir) = cfg.target_exe.parent() {
            cmd.current_dir(dir);
        }
        if let Err(e) = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            append_update_log(log, &format!("launch failed: {e}"));
        }
    } else {
        append_update_log(
            log,
            &format!("launch target missing: {}", cfg.target_exe.display()),
        );
    }
}

#[cfg(windows)]
fn spawn_windows_silent_update(staged: &StagedUpdate) -> Result<(), String> {
    use std::process::{Command, Stdio};

    let log_path = strip_verbatim_prefix(&paths::updates_dir().join("update.log"));
    match staged {
        StagedUpdate::Installed { installer_path, .. } => {
            // 原生拉起已校验的 NSIS 安装包：/S 静默升级 + /LAUNCH 完成后自动重启（见 windows-installer.nsi .onInstSuccess）
            Command::new(installer_path)
                .args(["/S", "/LAUNCH"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("无法启动静默安装程序: {e}"))
        }
        StagedUpdate::Portable {
            staged_exe_path,
            zip_path,
            target_exe,
            ..
        } => {
            // 原生拉起已校验解包的新版 mini-todo.exe 执行静默替换与重启，不经过 PowerShell/cmd
            Command::new(staged_exe_path)
                .arg(APPLY_PORTABLE_ARG)
                .arg("--parent-pid")
                .arg(std::process::id().to_string())
                .arg("--target")
                .arg(target_exe)
                .arg("--zip")
                .arg(zip_path)
                .arg("--log")
                .arg(&log_path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("无法启动便携版静默更新程序: {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str, url: &str) -> ReleaseAsset {
        ReleaseAsset {
            name: name.into(),
            download_url: url.into(),
            size: 1024,
            digest: None,
        }
    }

    #[test]
    fn classifies_installed_vs_portable_case_insensitively() {
        let installed = PathBuf::from("Users").join("Me").join("mini-todo");
        let exe_same = PathBuf::from("users")
            .join("me")
            .join("mini-todo")
            .join("mini-todo.exe");
        let exe_other = PathBuf::from("Portable")
            .join("mini-todo")
            .join("mini-todo.exe");
        assert_eq!(
            classify_windows_install_kind(&exe_same, Some(&installed)),
            WindowsInstallKind::Installed
        );
        assert_eq!(
            classify_windows_install_kind(&exe_other, Some(&installed)),
            WindowsInstallKind::Portable
        );
        assert_eq!(
            classify_windows_install_kind(&exe_same, None),
            WindowsInstallKind::Portable
        );
    }

    #[test]
    fn selects_trusted_windows_assets_for_each_install_kind() {
        let base = "https://github.com/dreamlonglll/mini-todo/releases/download/v3.3.0";
        let assets = vec![
            asset(
                "mini-todo_3.3.0_x64-setup.exe",
                &format!("{base}/mini-todo_3.3.0_x64-setup.exe"),
            ),
            asset(
                "mini-todo_3.3.0_x64-portable.zip",
                &format!("{base}/mini-todo_3.3.0_x64-portable.zip"),
            ),
            asset(
                "mini-todo_3.3.0_universal.dmg",
                &format!("{base}/mini-todo_3.3.0_universal.dmg"),
            ),
            asset("SHA256SUMS.txt", &format!("{base}/SHA256SUMS.txt")),
            // 不可信域应被跳过
            asset(
                "evil_x64-setup.exe",
                "https://evil.example.com/evil_x64-setup.exe",
            ),
        ];

        let setup =
            select_windows_asset(&assets, "3.3.0", WindowsInstallKind::Installed, false).unwrap();
        assert_eq!(setup.name, "mini-todo_3.3.0_x64-setup.exe");

        let portable =
            select_windows_asset(&assets, "3.3.0", WindowsInstallKind::Portable, false).unwrap();
        assert_eq!(portable.name, "mini-todo_3.3.0_x64-portable.zip");

        let sums = find_checksums_asset(&assets, false).unwrap();
        assert_eq!(sums.name, "SHA256SUMS.txt");
    }

    #[test]
    fn parses_and_reconciles_sha256_checksums() {
        let hash_a = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let hash_b = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

        assert_eq!(
            parse_asset_digest_sha256(Some(&format!("sha256:{}", hash_a.to_uppercase()))),
            Some(hash_a.to_string())
        );
        assert_eq!(parse_asset_digest_sha256(Some("md5:1234")), None);

        let sums = format!(
            "# comment\n{hash_a}  mini-todo_3.3.0_x64-setup.exe\n{hash_b} *./mini-todo_3.3.0_x64-portable.zip\n"
        );
        assert_eq!(
            parse_sha256_for_file(&sums, "mini-todo_3.3.0_x64-setup.exe"),
            Some(hash_a.to_string())
        );
        assert_eq!(
            parse_sha256_for_file(&sums, "mini-todo_3.3.0_x64-portable.zip"),
            Some(hash_b.to_string())
        );
        assert_eq!(parse_sha256_for_file(&sums, "missing.exe"), None);

        // 一致时通过
        assert_eq!(
            reconcile_expected_sha256(Some(hash_a.into()), Some(hash_a.into()), true, "a.exe")
                .unwrap(),
            hash_a
        );
        // 不一致拒绝
        assert!(
            reconcile_expected_sha256(Some(hash_a.into()), Some(hash_b.into()), true, "a.exe")
                .is_err()
        );
        // SUMS 存在但缺记录拒绝
        assert!(reconcile_expected_sha256(Some(hash_a.into()), None, true, "a.exe").is_err());
        // 两边都缺失拒绝
        assert!(reconcile_expected_sha256(None, None, false, "a.exe").is_err());
    }

    #[test]
    fn remote_changelog_urls_and_section_slicing() {
        let urls = remote_changelog_urls("v3.3.0");
        assert_eq!(urls.len(), 2);
        assert!(urls[0].starts_with("https://raw.githubusercontent.com/"));
        assert!(urls[1].starts_with("https://cdn.jsdelivr.net/gh/"));
        assert!(remote_changelog_urls("../evil").is_empty());

        let md = "\
## 3.3.0（2026-12-10）
- 新增应用内静默更新

## 3.2.3（2026-12-05）
- 修复同步问题

## 3.2.2（2026-12-03）
- 已安装版本
";
        let notes = resolve_notes_from_changelog(md, "3.2.2", "3.3.0").unwrap();
        match notes {
            ReleaseNotes::Sections(sections) => {
                let versions: Vec<&str> = sections.iter().map(|s| s.version.as_str()).collect();
                assert_eq!(versions, vec!["3.3.0", "3.2.3"]);
            }
            other => panic!("应解析为多版本 Sections，实际 {other:?}"),
        }
        assert!(resolve_notes_from_changelog(md, "3.3.0", "3.3.0").is_none());
        assert_eq!(
            fallback_release_notes("  ## 更新内容\n- A  "),
            ReleaseNotes::ReleaseBody("## 更新内容\n- A".into())
        );
        assert_eq!(fallback_release_notes("   "), ReleaseNotes::Empty);
    }

    #[test]
    fn formats_byte_sizes_and_strips_verbatim_prefixes() {
        assert_eq!(format_byte_size(512), "512 B");
        assert_eq!(format_byte_size(2048), "2.0 KB");
        assert_eq!(format_byte_size(512 * 1024), "512 KB");
        assert_eq!(format_byte_size(25 * 1024 * 1024), "25.0 MB");

        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\C:\Users\me\mini-todo.exe")),
            PathBuf::from(r"C:\Users\me\mini-todo.exe")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\mini-todo.exe")),
            PathBuf::from(r"\\server\share\mini-todo.exe")
        );

        assert_eq!(
            extract_package_version("mini-todo_3.2.3_x64-setup.exe"),
            Some("3.2.3")
        );
        assert_eq!(
            extract_package_version("3.2.3-mini-todo.exe"),
            Some("3.2.3")
        );
        assert_eq!(extract_package_version("update.log"), None);
    }

    #[test]
    fn cleanup_updates_dir_removes_part_and_old_versions_only() {
        let dir =
            std::env::temp_dir().join(format!("mini-todo-updater-cleanup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let part = dir.join("mini-todo_3.3.0_x64-setup.exe.part");
        let old_setup = dir.join("mini-todo_3.2.2_x64-setup.exe");
        let old_staged = dir.join("3.2.1-mini-todo.exe");
        let newer_setup = dir.join("mini-todo_3.3.0_x64-setup.exe");
        let log_file = dir.join("update.log");
        for p in [&part, &old_setup, &old_staged, &newer_setup, &log_file] {
            std::fs::write(p, b"test").unwrap();
        }

        cleanup_updates_dir(&dir, "3.2.2");

        assert!(!part.exists(), ".part 临时文件应被清理");
        assert!(!old_setup.exists(), "<= 当前版本的安装包应被清理");
        assert!(!old_staged.exists(), "<= 当前版本的解包 exe 应被清理");
        assert!(newer_setup.exists(), "> 当前版本的已下载安装包应保留复用");
        assert!(log_file.exists(), "日志文件不应被删除");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_apply_update_portable_args_and_swaps_atomically() {
        use std::ffi::OsString;

        let normal: Vec<OsString> = vec!["mini-todo.exe".into(), "--autostart".into()];
        assert_eq!(parse_apply_update_args(&normal), None);

        let args: Vec<OsString> = vec![
            "3.3.0-mini-todo.exe".into(),
            APPLY_PORTABLE_ARG.into(),
            "--parent-pid".into(),
            "4242".into(),
            "--target".into(),
            "D:/App/mini-todo.exe".into(),
            "--zip".into(),
            "D:/Cache/pkg.zip".into(),
            "--log".into(),
            "D:/Cache/update.log".into(),
        ];
        let parsed = parse_apply_update_args(&args).unwrap();
        assert_eq!(parsed.parent_pid, 4242);
        assert_eq!(parsed.target_exe, PathBuf::from("D:/App/mini-todo.exe"));
        assert_eq!(parsed.zip_path, Some(PathBuf::from("D:/Cache/pkg.zip")));
        assert_eq!(parsed.log_path, Some(PathBuf::from("D:/Cache/update.log")));

        let dir =
            std::env::temp_dir().join(format!("mini-todo-portable-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let target = dir.join("mini-todo.exe");
        let staged = dir.join("3.3.0-mini-todo.exe");
        let zip = dir.join("mini-todo_3.3.0_x64-portable.zip");
        let log = dir.join("update.log");
        std::fs::write(&target, b"old-version").unwrap();
        std::fs::write(&staged, b"new-version-v3.3.0").unwrap();
        std::fs::write(&zip, b"zip-bytes").unwrap();

        apply_portable_swap(&staged, &target, Some(&zip), Some(&log)).unwrap();

        assert_eq!(std::fs::read(&target).unwrap(), b"new-version-v3.3.0");
        assert!(!zip.exists(), "替换成功后应删除 zip 包");
        assert!(!with_appended_suffix(&target, ".old").exists());
        assert!(!with_appended_suffix(&target, ".new").exists());
        assert!(
            std::fs::read_to_string(&log)
                .unwrap()
                .contains("portable swap ok")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn verify_staged_before_launch_catches_tampering_and_missing_files() {
        let dir =
            std::env::temp_dir().join(format!("mini-todo-updater-verify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let installer = dir.join("mini-todo_3.3.0_x64-setup.exe");
        std::fs::write(&installer, b"installer-bytes").unwrap();
        let (size, sha) = sha256_file(&installer).unwrap();

        let valid = StagedUpdate::Installed {
            installer_path: installer.clone(),
            expected_sha256: sha.clone(),
            expected_size: size,
        };
        assert!(verify_staged_before_launch(&valid).is_ok());

        // 篡改后应拒绝并删除损坏文件
        std::fs::write(&installer, b"tampered-bytes!").unwrap();
        assert!(verify_staged_before_launch(&valid).is_err());
        assert!(!installer.exists());

        // 便携版：有效文件且目标目录可写时通过
        let staged_exe = dir.join("3.3.0-mini-todo.exe");
        std::fs::write(&staged_exe, b"MZ-portable").unwrap();
        let (_, exe_sha) = sha256_file(&staged_exe).unwrap();
        let portable = StagedUpdate::Portable {
            staged_exe_path: staged_exe.clone(),
            staged_sha256: exe_sha,
            zip_path: dir.join("mini-todo_3.3.0_x64-portable.zip"),
            target_exe: dir.join("mini-todo.exe"),
        };
        assert!(verify_staged_before_launch(&portable).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
