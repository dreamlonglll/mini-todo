//! 窗口管理：按种类打开 / 聚焦窗口、记录句柄、模态子窗口（旧版 `isModalOpen`）、子窗口关闭回调、
//! 在打开方所在显示器居中、统一的窗口参数。
//!
//! | 模块 | 窗口 |
//! |---|---|
//! | `block.rs` | 桌面块（清单窗口 / 日历窗口）的标识 `BlockKey` 与自绘移动 / 缩放 `BlockDrag` |
//! | `drag.rs` / `snap.rs` | 自绘移动 / 缩放与吸附对齐的公共纯逻辑（收纳箱与清单 / 日历窗口共用；跨窗口运行时在 `services::snap`） |
//! | `list_window`（`list_window.rs` + `list_window/`） | 待办清单窗口（每个清单一个，透明、无系统标题栏；默认清单窗口 = 以前的主窗口）：标题栏、列表 / 四象限、FAB、遮罩 |
//! | `calendar_window`（`calendar_window.rs` + `calendar_window/`） | 日历窗口（单例，透明、无系统标题栏）：月份导航、6 周网格、跨天条 |
//! | `editor/` | 待办详情 / 编辑（只读 ⇄ 编辑、表单、子任务面板、描述放大编辑） |
//! | `subtask.rs` | 子任务查看 / 编辑 |
//! | `completed.rs` | 已完成 |
//! | `changelog.rs` | 更新日志（升级后自动弹出 / 设置 → 关于） |
//! | `update.rs` | 版本更新弹窗（发现新版本时展示升级日志，Windows 支持静默下载升级重启） |
//! | `notification.rs` | 应用内通知（透明、置顶、不抢焦点） |
//! | `settings/` | 设置（常规 / 外观 / 数据与同步 / 屏幕配置 / 关于） |
//! | `fence/` | 桌面收纳箱（透明；Windows 嵌入桌面层，macOS 是桌面图标层之上的不激活应用的面板） |
//! | `gallery.rs` | 控件样例（仅调试） |
//! | `unsaved.rs` | 未保存的修改：关窗、退出 / 更新重启、清单被别处删除之前先问（编辑、子任务窗口登记） |
//!
//! ## 模态子窗口（旧版 `isModalOpen` 语义）
//!
//! 每个打开方（清单窗口、日历窗口、已完成窗口、编辑窗口、设置窗口（关于页的更新日志））同一时刻只允许一个子窗口：再请求时直接把已有子窗口带到前台、
//! 不再打开。打开期间打开方显示 [`modal_overlay`]（满窗遮罩，点击把子窗口带到前台），打开方获得焦点时
//! 调 [`WindowManager::forward_activation`] 把焦点交给子窗口。子窗口关闭后 [`WindowManager`] 全局变化
//! （打开方 `cx.observe_global::<WindowManager>` 重绘），并执行打开时登记的关闭回调（刷新数据等）。
//! 打开方是清单 / 日历窗口（以前的主窗口）时，子窗口关闭后自动重新拉待办，设置窗口另外重读设置并重建自动同步。
//!
//! Windows 上子窗口以打开方为 owner（始终在打开方之上、不单独占任务栏按钮），与旧版 Tauri `parent` 一致；
//! 托盘「添加待办项」打开的编辑窗口仍以默认清单窗口为模态打开方，但没有 owner（[`ChildOf::unowned`]）。macOS 上没有 owner
//! 关系（`platform::set_owner` 是 no-op），模态语义只靠遮罩与 [`WindowManager::forward_activation`]。
//!
//! 清单 / 日历窗口登记为 [`WindowKind::List`] / [`WindowKind::Calendar`]，key 与 core 窗口属性表相同（`list:<清单 id>` /
//! `calendar`，[`BlockKey::registry_key`]）；开 / 关 / 显示 / 隐藏在 `services::block_windows`。

pub mod block;
pub mod calendar_window;
pub mod changelog;
pub mod completed;
pub mod drag;
pub mod editor;
pub mod fence;
pub mod gallery;
pub mod list_window;
pub mod notification;
pub mod settings;
pub mod snap;
pub mod subtask;
pub mod unsaved;
pub mod update;

use std::collections::HashMap;

use gpui_kit::base::Root;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, BorrowAppContext as _, Bounds, CursorStyle,
    DisplayId, Entity, Global, InteractiveElement as _, IntoElement, MouseButton, Pixels, Render,
    SharedString, Size, Styled as _, Subscription, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle, WindowId,
    WindowKind as GpuiWindowKind, WindowOptions, div, point, px, size, transparent_black,
};

use self::block::BlockKey;
use crate::platform::{self, Hwnd, MonitorInfo, PhysRect};
use crate::theme;

/// 窗口种类
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowKind {
    /// 待办清单窗口（每个清单一个；登记 key `list:<清单 id>`）
    List,
    /// 日历窗口（单例；登记 key `calendar`）
    Calendar,
    Editor,
    Subtask,
    Settings,
    Completed,
    /// 更新日志（升级后自动弹出、设置 → 关于）
    Changelog,
    /// 版本更新弹窗（标题栏红点、设置 → 关于「检查更新」/ 新版本徽标）
    Update,
    Notification,
    Fence,
    /// 调试用的控件样例窗口（`MINI_TODO_DEBUG_OPEN=gallery`）
    Gallery,
}

/// 子窗口的打开方（模态追踪 + 居中 + owner）
#[derive(Clone, Debug)]
pub struct ChildOf {
    /// 模态追踪的打开方（它会显示遮罩）
    pub opener: AnyWindowHandle,
    /// 是否以打开方为 owner（Windows：始终在其上、不单独占任务栏）
    pub owned: bool,
    monitor: Option<MonitorInfo>,
    opener_hwnd: Option<Hwnd>,
    opener_bounds: Option<Bounds<Pixels>>,
}

impl ChildOf {
    /// 在打开方自己的事件处理里用（打开方窗口正被借用，不能再 `update_window` 它）
    pub fn window(window: &Window, cx: &App) -> Self {
        Self {
            opener: window.window_handle(),
            owned: true,
            monitor: platform::monitor_of_window(window, cx),
            opener_hwnd: platform::hwnd(window),
            opener_bounds: Some(window.bounds()),
        }
    }

    /// 只有句柄时（托盘、后台任务）；打开方正被借用时取不到显示器，按主显示器居中
    pub fn handle(opener: AnyWindowHandle, cx: &mut App) -> Self {
        let info = cx
            .update_window(opener, |_, window, cx| {
                (
                    platform::monitor_of_window(window, cx),
                    platform::hwnd(window),
                    window.bounds(),
                )
            })
            .ok();
        Self {
            opener,
            owned: true,
            monitor: info.as_ref().and_then(|(m, _, _)| m.clone()),
            opener_hwnd: info.as_ref().and_then(|(_, h, _)| *h),
            opener_bounds: info.map(|(_, _, b)| b),
        }
    }

    /// 不设 owner（托盘新建待办：独立顶层窗口，会出现在任务栏）
    pub fn unowned(mut self) -> Self {
        self.owned = false;
        self
    }
}

/// 在显示器（整块，不是工作区）上居中的逻辑矩形：`x = round(mon.x/s + (mon.w/s − W)/2)`，y 同理；
/// 没有显示器信息时以打开方窗口为中心
pub fn centered_bounds(
    monitor: Option<&MonitorInfo>,
    opener_bounds: Option<Bounds<Pixels>>,
    window_size: Size<Pixels>,
) -> Bounds<Pixels> {
    let (w, h) = (f32::from(window_size.width), f32::from(window_size.height));
    let (cx, cy, cw, ch) = match (monitor, opener_bounds) {
        (Some(m), _) => {
            let r = m.logical_rect();
            (
                f32::from(r.origin.x),
                f32::from(r.origin.y),
                f32::from(r.size.width),
                f32::from(r.size.height),
            )
        }
        (None, Some(b)) => (
            f32::from(b.origin.x),
            f32::from(b.origin.y),
            f32::from(b.size.width),
            f32::from(b.size.height),
        ),
        (None, None) => (0., 0., w, h),
    };
    Bounds::new(
        point(
            px((cx + (cw - w) / 2.).round()),
            px((cy + (ch - h) / 2.).round()),
        ),
        window_size,
    )
}

/// 统一的窗口参数
#[derive(Clone, Debug)]
pub struct WindowSpec {
    /// 系统窗口标题（任务栏 / Alt+Tab）
    pub title: SharedString,
    /// 客户区（= 可见区域）的逻辑矩形（全局逻辑坐标；macOS 上由 [`open_window`] 换成 GPUI 要的显示器本地坐标）
    pub bounds: Bounds<Pixels>,
    /// 客户区的精确物理矩形（主窗口按屏幕配置恢复、收纳箱按库里的几何）。`None` 时取 `bounds` × 目标显示器缩放。
    /// 建窗后 [`open_window`] 按它校正一次（GPUI 按 `bounds` 建出的客户区会偏，见 `platform` 模块文档）
    pub client_rect: Option<PhysRect>,
    pub display_id: Option<DisplayId>,
    pub resizable: bool,
    pub minimizable: bool,
    /// 透明窗口（主窗口 / 通知 / 收纳箱）：Root 背景覆盖为透明，界面自己画圆角底
    pub transparent: bool,
    pub focus: bool,
    pub show: bool,
    pub kind: GpuiWindowKind,
    pub min_size: Option<Size<Pixels>>,
}

impl WindowSpec {
    pub fn new(title: impl Into<SharedString>, bounds: Bounds<Pixels>) -> Self {
        Self {
            title: title.into(),
            bounds,
            client_rect: None,
            display_id: None,
            resizable: true,
            minimizable: true,
            transparent: false,
            focus: true,
            show: true,
            kind: GpuiWindowKind::Normal,
            min_size: None,
        }
    }

    /// 无系统标题栏（`decorations: false`）的 GPUI 窗口参数
    pub fn options(&self) -> WindowOptions {
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(self.bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(self.title.clone()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            focus: self.focus,
            show: self.show,
            kind: self.kind.clone(),
            is_movable: true,
            // 只对 macOS 生效：标题栏都是自绘的（非 Windows 按下时 `start_window_move`），整个内容区由应用处理，
            // AppKit 不再从顶部那条标题栏区域拖窗、也不为区分双击而延迟标题栏上的点击
            app_owns_titlebar_drag: true,
            is_resizable: self.resizable,
            is_minimizable: self.minimizable,
            display_id: self.display_id,
            window_background: if self.transparent {
                WindowBackgroundAppearance::Transparent
            } else {
                WindowBackgroundAppearance::Opaque
            },
            app_id: Some("mini-todo".into()),
            window_min_size: self.min_size,
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        }
    }
}

/// 打开一个窗口（根视图包一层 `Root`，透明窗口把 Root 背景覆盖为透明），建好后去掉 `WS_SYSMENU`、按客户区校正位置与尺寸
pub fn open_window<V: Render>(
    cx: &mut App,
    spec: &WindowSpec,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> gpui_kit::Result<WindowHandle<Root>> {
    let transparent = spec.transparent;
    let mut options = spec.options();
    if let Some(WindowBounds::Windowed(bounds)) = options.window_bounds {
        // macOS 的 GPUI 按显示器本地坐标建窗；Windows / Linux 原样
        let (bounds, display_id) = platform::creation_bounds(cx, bounds, options.display_id);
        options.window_bounds = Some(WindowBounds::Windowed(bounds));
        options.display_id = display_id;
    }
    let handle = cx.open_window(options, move |window, cx| {
        // 默认在 GPUI 销毁窗口前清理 AppKit 响应链。清单、日历、收纳箱，以及编辑、子任务窗口（`unsaved::guard`）在 build 中覆盖此回调。
        #[cfg(target_os = "macos")]
        window.on_window_should_close(cx, |window, cx| {
            platform::remove_window(window, cx);
            false
        });
        let view = build(window, cx);
        cx.new(|cx| {
            let root = Root::new(view, window, cx);
            if transparent {
                root.bg(transparent_black())
            } else {
                root
            }
        })
    })?;
    adjust_native_window(cx, handle.into(), spec);
    Ok(handle)
}

/// 建窗后的客户区目标（物理像素）：显式给出的 `client_rect`，否则 `bounds` × 目标显示器（没指定时主显示器）缩放
fn client_target(spec: &WindowSpec, monitors: &[MonitorInfo]) -> PhysRect {
    spec.client_rect.unwrap_or_else(|| {
        let scale = spec
            .display_id
            .and_then(|id| monitors.iter().find(|m| m.display_id == id))
            .or_else(|| monitors.iter().find(|m| m.primary))
            .map_or(1.0, |m| m.scale);
        PhysRect::from_logical(spec.bounds, scale)
    })
}

/// 建好后（App 未借用时）补上 GPUI 没做对的两件事（原因见 `platform` 模块文档）：
///
/// 1. 去掉 `WS_SYSMENU`：GPUI 的无标题栏窗口仍带标题栏样式，DWM 会把系统标题栏按钮画在半透明客户区下面透出来；
/// 2. 按客户区摆到规格位置：GPUI 按逻辑 `window_bounds` 建窗时把不可见边框算错（客户区比请求的高半个底边框）。
///    通知的叠放、主窗口居中、子窗口居中、收纳箱几何都靠它。
///
/// 这个前台任务在 `open_window` 返回前就已排队，窗口代码之后排的 Win32 操作（通知按真实尺寸再摆、主窗口切模式、
/// 收纳箱嵌入桌面后再显示）都在它后面执行——所以隐藏建窗的窗口（收纳箱）显示时已经没有标题栏按钮。
/// 建窗时就显示的窗口（`spec.show`，GPUI 在建窗过程中就已显示）从显示到这个任务执行之间仍带着 `WS_SYSMENU`。
///
/// macOS：建好后**立即**隐藏系统红绿灯（[`Hwnd::prepare_after_open`]，不触发 GPUI 回调，建窗时就显示的窗口也不会闪一下）；
/// 上面两件事里第 1 件是 no-op，第 2 件按物理像素校正（GPUI 按显示器本地坐标建窗时已经摆对，通常不再移动）。
/// Linux 没有原生句柄，不做
fn adjust_native_window(cx: &mut App, handle: AnyWindowHandle, spec: &WindowSpec) {
    let Some(hwnd) = cx
        .update_window(handle, |_, window, _| platform::hwnd(window))
        .ok()
        .flatten()
    else {
        return;
    };
    hwnd.prepare_after_open();
    let target = client_target(spec, &platform::monitors(cx));
    // macOS：NSPanel（通知用的 `PopUp`）建窗时还带着默认的 hidesOnDeactivate，应用不在前台时可能刚显示就被藏起来；
    // prepare_after_open 已关掉这个行为，这里对本该显示的窗口补一次显示。Windows / Linux 不做
    let reshow = spec.show && cfg!(target_os = "macos");
    cx.spawn(async move |_| {
        // 先改样式再摆窗：SWP_FRAMECHANGED 之后量到的边框才是最终的（WS_SYSMENU 本身不改边框厚度）
        hwnd.set_system_menu(false);
        hwnd.set_client_rect(target);
        if reshow && !hwnd.is_visible() {
            hwnd.show();
        }
    })
    .detach();
}

struct Registered {
    kind: WindowKind,
    key: Option<String>,
    handle: AnyWindowHandle,
}

type CloseCallback = Box<dyn FnOnce(&mut App)>;

/// 全部窗口与模态关系（Global）
#[derive(Default)]
pub struct WindowManager {
    windows: HashMap<WindowId, Registered>,
    /// 打开方 → 它的模态子窗口
    modal_children: HashMap<WindowId, AnyWindowHandle>,
    on_closed: HashMap<WindowId, Vec<CloseCallback>>,
    /// 会弄丢用户输入的窗口（[`unsaved::guard`]）
    guards: HashMap<WindowId, unsaved::Guard>,
    /// 退出 / 更新重启前的检查
    leaving: unsaved::LeaveCheck,
    _closed: Option<Subscription>,
}

impl Global for WindowManager {}

impl WindowManager {
    /// `main` 里调用一次
    pub fn init(cx: &mut App) {
        let subscription = cx.on_window_closed(WindowManager::handle_closed);
        cx.set_global(WindowManager {
            _closed: Some(subscription),
            ..Default::default()
        });
    }

    fn handle_closed(cx: &mut App, id: WindowId) {
        let callbacks = cx.update_global::<WindowManager, _>(|manager, _| {
            manager.windows.remove(&id);
            manager
                .modal_children
                .retain(|_, child| child.window_id() != id);
            manager.modal_children.remove(&id);
            manager.guards.remove(&id);
            // 正在问要不要放弃修改的窗口没了（没有回答）：下次退出重新检查
            if matches!(manager.leaving, unsaved::LeaveCheck::Asking(asking) if asking.window_id() == id)
            {
                manager.leaving = unsaved::LeaveCheck::Idle;
            }
            manager.on_closed.remove(&id).unwrap_or_default()
        });
        for callback in callbacks {
            callback(cx);
        }
    }

    /// 登记窗口（`key`：清单 / 日历窗口 `list:<id>` / `calendar`、收纳箱 `fence-{id}`、通知 `notification_{n}` 等，可为空）
    pub fn register(cx: &mut App, kind: WindowKind, key: Option<String>, handle: AnyWindowHandle) {
        cx.update_global::<WindowManager, _>(|manager, _| {
            manager
                .windows
                .insert(handle.window_id(), Registered { kind, key, handle });
        });
    }

    /// 窗口关闭后执行一次（打开方刷新数据等）
    pub fn on_closed(
        cx: &mut App,
        handle: AnyWindowHandle,
        callback: impl FnOnce(&mut App) + 'static,
    ) {
        cx.update_global::<WindowManager, _>(|manager, _| {
            manager
                .on_closed
                .entry(handle.window_id())
                .or_default()
                .push(Box::new(callback));
        });
    }

    /// 清单 / 日历窗口 `key` 的句柄（含原生隐藏着的；还没开窗 / Linux 上已关掉时 `None`）
    pub fn block_window(cx: &App, key: BlockKey) -> Option<AnyWindowHandle> {
        let kind = match key {
            BlockKey::List(_) => WindowKind::List,
            BlockKey::Calendar => WindowKind::Calendar,
        };
        Self::find(cx, kind, &key.registry_key())
    }

    /// 默认清单窗口（以前的主窗口）：托盘「添加待办项」/「打开设置」的打开方。整个应用的提示（导入成功、自动同步失败……）
    /// 不再固定显示在这里，见 `services::notice`
    pub fn default_list(cx: &App) -> Option<AnyWindowHandle> {
        Self::block_window(cx, BlockKey::DEFAULT_LIST)
    }

    pub fn kind_of(cx: &App, id: WindowId) -> Option<WindowKind> {
        cx.try_global::<WindowManager>()?
            .windows
            .get(&id)
            .map(|r| r.kind)
    }

    /// 某种类的全部窗口
    pub fn all(cx: &App, kind: WindowKind) -> Vec<AnyWindowHandle> {
        cx.try_global::<WindowManager>()
            .map(|m| {
                m.windows
                    .values()
                    .filter(|r| r.kind == kind)
                    .map(|r| r.handle)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 按 key 找窗口
    pub fn find(cx: &App, kind: WindowKind, key: &str) -> Option<AnyWindowHandle> {
        cx.try_global::<WindowManager>()?
            .windows
            .values()
            .find(|r| r.kind == kind && r.key.as_deref() == Some(key))
            .map(|r| r.handle)
    }

    /// 打开方当前的模态子窗口
    pub fn modal_child(cx: &App, opener: WindowId) -> Option<AnyWindowHandle> {
        cx.try_global::<WindowManager>()?
            .modal_children
            .get(&opener)
            .copied()
    }

    pub fn has_modal_child(cx: &App, opener: WindowId) -> bool {
        Self::modal_child(cx, opener).is_some()
    }

    /// 清单 / 日历窗口的 [`BlockKey`]（其它窗口 `None`）
    pub fn block_key_of(cx: &App, id: WindowId) -> Option<BlockKey> {
        let registered = cx.try_global::<WindowManager>()?.windows.get(&id)?;
        match registered.kind {
            WindowKind::List | WindowKind::Calendar => {
                registered.key.as_deref().and_then(BlockKey::parse)
            }
            _ => None,
        }
    }

    /// 是否有清单 / 日历窗口开着模态子窗口（5s 轮询、同步后据此不重拉列表、只通知开着的详情窗口
    /// （`AppState::watch_changes`）：以前是"主窗口有模态子窗口"）
    pub fn any_block_has_modal_child(cx: &App) -> bool {
        cx.try_global::<WindowManager>().is_some_and(|m| {
            m.modal_children.keys().any(|opener| {
                m.windows
                    .get(opener)
                    .is_some_and(|r| matches!(r.kind, WindowKind::List | WindowKind::Calendar))
            })
        })
    }

    /// 把打开方的模态子窗口带到前台；没有返回 false
    pub fn focus_modal_child(cx: &mut App, opener: WindowId) -> bool {
        let Some(child) = Self::modal_child(cx, opener) else {
            return false;
        };
        cx.update_window(child, |_, window, cx| platform::bring_to_front(window, cx))
            .is_ok()
    }

    /// 打开方获得焦点时调用（`cx.observe_window_activation` 里）：有模态子窗口就把焦点交给它，返回 true
    pub fn forward_activation(window: &Window, cx: &mut App) -> bool {
        if !window.is_window_active() {
            return false;
        }
        Self::focus_modal_child(cx, window.window_handle().window_id())
    }

    /// 打开子窗口（`parent` 为 `None` 时是独立窗口）：
    /// - 打开方已有模态子窗口 → 带到前台，返回 `None`
    /// - 在打开方所在显示器居中（`spec.bounds` 只用其尺寸）、登记、设 owner、记录模态关系
    /// - 打开方是清单 / 日历窗口（以前的主窗口）时，子窗口关闭后自动 `AppState::reload_todos`；设置窗口另外重读设置并重建
    ///   自动同步（旧 MainView 的 `tauri://destroyed` 处理）。其它刷新用 [`Self::on_closed`] 自己登记
    pub fn open_child<V: Render>(
        cx: &mut App,
        parent: Option<&ChildOf>,
        kind: WindowKind,
        key: Option<String>,
        mut spec: WindowSpec,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
    ) -> Option<AnyWindowHandle> {
        if let Some(parent) = parent
            && Self::focus_modal_child(cx, parent.opener.window_id())
        {
            return None;
        }
        let monitor = match parent {
            Some(p) => p.monitor.clone(),
            None => platform::primary_monitor(cx),
        };
        spec.bounds = centered_bounds(
            monitor.as_ref(),
            parent.and_then(|p| p.opener_bounds),
            spec.bounds.size,
        );
        spec.display_id = monitor.as_ref().map(|m| m.display_id);
        let handle: AnyWindowHandle = match open_window(cx, &spec, build) {
            Ok(handle) => handle.into(),
            Err(e) => {
                log::error!("[window] 打开 {kind:?} 窗口失败: {e}");
                return None;
            }
        };
        Self::register(cx, kind, key, handle);
        if let Some(parent) = parent {
            let opener_id = parent.opener.window_id();
            cx.update_global::<WindowManager, _>(|manager, _| {
                manager.modal_children.insert(opener_id, handle);
            });
            if parent.owned
                && let Some(owner) = parent.opener_hwnd
            {
                let _ = cx.update_window(handle, |_, window, cx| {
                    platform::set_owner(window, cx, Some(owner));
                });
            }
            // 旧 MainView：主窗口（现在是任一清单 / 日历窗口）的子窗口销毁后 fetchTodos()；设置窗口另外
            // reloadAppSettings() + startAutoSync()
            if Self::block_key_of(cx, opener_id).is_some() {
                Self::on_closed(cx, handle, move |cx| {
                    let state = crate::state::AppState::global(cx);
                    state.update(cx, |state, cx| {
                        state.reload_todos(cx);
                        if kind == WindowKind::Settings {
                            state.reload_app_settings(cx).detach();
                        }
                    });
                    if kind == WindowKind::Settings {
                        crate::services::auto_sync::start(cx);
                    }
                });
            }
        }
        Some(handle)
    }

    /// 直接关掉窗口，不问有没有未保存的修改（用户要关走 [`unsaved::request_close`]）
    pub fn close(cx: &mut App, handle: AnyWindowHandle) {
        let _ = cx.update_window(handle, |_, window, cx| {
            platform::remove_window(window, cx);
        });
    }
}

/// 打开方的模态遮罩（旧版 `.modal-overlay`）：满窗 `rgba(0,0,0,alpha)`（清单 / 日历窗口、已完成 0.3，编辑窗口 0.15），
/// `cursor: not-allowed`，按下把子窗口带到前台。打开方 render 的**最后一个**子元素；没有模态子窗口时返回 `None`。
pub fn modal_overlay(window: &Window, cx: &App, alpha: f32) -> Option<AnyElement> {
    let opener = window.window_handle().window_id();
    WindowManager::has_modal_child(cx, opener).then(|| {
        div()
            .id("modal-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::rgba_css(0, 0, 0, alpha))
            .cursor(CursorStyle::OperationNotAllowed)
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                WindowManager::focus_modal_child(cx, opener);
            })
            .into_any_element()
    })
}

/// 逻辑尺寸
pub fn logical_size(width: f32, height: f32) -> Size<Pixels> {
    size(px(width), px(height))
}

// ----------------------------------------------------------------------
// MINI_TODO_DEBUG_OPEN（仅 debug 构建）：启动后额外打开指定窗口，供截图脚本使用
// ----------------------------------------------------------------------

/// `MINI_TODO_DEBUG_OPEN` 里的一项
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DebugOpen {
    /// 默认清单窗口（`main`，以前的主窗口；启动时总是打开，这一项只把它带到前面）
    Main,
    /// 显示清单 `id` 的窗口（`list:<id>`；没开过就开窗）
    List(i64),
    /// 新建一个清单并进入改名（`list:new`，与托盘「新增待办清单」相同）
    NewList,
    Editor {
        todo_id: Option<i64>,
        mode: editor::EditorMode,
    },
    Subtask {
        subtask_id: i64,
        mode: subtask::SubtaskMode,
    },
    Settings(settings::SettingsTab),
    Completed,
    Notification {
        todo_id: Option<i64>,
    },
    Fence(i64),
    /// 在默认清单窗口里弹一条 ElMessage（`toast:<success|info|warning|error>:<文字>`）
    Toast(crate::ui::message::MessageKind, String),
    /// 在默认清单窗口里弹 ElMessageBox.confirm（`confirm:<标题>:<内容>`，warning 图标、`确定` / `取消`）
    Confirm(String, String),
    /// 控件样例窗口（`gallery`）
    Gallery,
    /// 显示日历窗口（`calendar`：与在设置 / 托盘里打开「显示日历」相同）
    Calendar,
    /// 新建一个收纳箱（`fence:new`，与托盘「新增收纳箱」相同）
    NewFence,
    /// 更新日志窗口，显示全部版本（`changelog`，同设置 → 关于「更新日志」）
    Changelog,
    /// 版本更新弹窗（`update`，配合 `MINI_TODO_DEBUG_LATEST_VERSION` 预览）
    Update,
}

/// 解析 `main,list:3,list:new,editor:1:view,editor:new,subtask:3:edit,settings:general,completed,changelog,notification:1,fence:1`；
/// 无法识别的项记 warning 并跳过
pub fn parse_debug_open(spec: &str) -> Vec<DebugOpen> {
    spec.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|item| {
            let parts: Vec<&str> = item.split(':').map(str::trim).collect();
            let parsed = match parts.as_slice() {
                ["main"] => Some(DebugOpen::Main),
                ["list", "new"] => Some(DebugOpen::NewList),
                ["list", id] => id.parse().ok().map(DebugOpen::List),
                ["editor"] | ["editor", "new"] => Some(DebugOpen::Editor {
                    todo_id: None,
                    mode: editor::EditorMode::Edit,
                }),
                ["editor", id] => id.parse().ok().map(|id| DebugOpen::Editor {
                    todo_id: Some(id),
                    mode: editor::EditorMode::View,
                }),
                ["editor", id, mode] => {
                    let mode = editor::EditorMode::parse(mode)?;
                    id.parse().ok().map(|id| DebugOpen::Editor {
                        todo_id: Some(id),
                        mode,
                    })
                }
                ["subtask", id] => id.parse().ok().map(|subtask_id| DebugOpen::Subtask {
                    subtask_id,
                    mode: subtask::SubtaskMode::View,
                }),
                ["subtask", id, mode] => {
                    let mode = subtask::SubtaskMode::parse(mode)?;
                    id.parse()
                        .ok()
                        .map(|subtask_id| DebugOpen::Subtask { subtask_id, mode })
                }
                ["settings"] => Some(DebugOpen::Settings(settings::SettingsTab::General)),
                ["settings", tab] => settings::SettingsTab::parse(tab).map(DebugOpen::Settings),
                ["completed"] => Some(DebugOpen::Completed),
                ["changelog"] => Some(DebugOpen::Changelog),
                ["update"] => Some(DebugOpen::Update),
                ["notification"] => Some(DebugOpen::Notification { todo_id: None }),
                ["notification", id] => id
                    .parse()
                    .ok()
                    .map(|id| DebugOpen::Notification { todo_id: Some(id) }),
                ["fence", "new"] => Some(DebugOpen::NewFence),
                ["fence", id] => id.parse().ok().map(DebugOpen::Fence),
                ["gallery"] => Some(DebugOpen::Gallery),
                ["calendar"] => Some(DebugOpen::Calendar),
                ["toast", kind, text @ ..] if !text.is_empty() => {
                    use crate::ui::message::MessageKind;
                    let kind = match *kind {
                        "success" => Some(MessageKind::Success),
                        "info" => Some(MessageKind::Info),
                        "warning" => Some(MessageKind::Warning),
                        "error" => Some(MessageKind::Error),
                        _ => None,
                    };
                    kind.map(|kind| DebugOpen::Toast(kind, text.join(":")))
                }
                ["confirm", title, message @ ..] if !message.is_empty() => {
                    Some(DebugOpen::Confirm(title.to_string(), message.join(":")))
                }
                _ => None,
            };
            if parsed.is_none() {
                log::warn!("[debug] 无法识别的 MINI_TODO_DEBUG_OPEN 项: {item}");
            }
            parsed
        })
        .collect()
}

/// 打开 `MINI_TODO_DEBUG_OPEN` 指定的窗口（不走模态关系，清单窗口不显示遮罩，便于截图）
pub fn open_debug(cx: &mut App, items: &[DebugOpen]) {
    use crate::services::block_windows;
    for item in items {
        log::info!("[debug] MINI_TODO_DEBUG_OPEN 打开 {item:?}");
        match item {
            DebugOpen::Main => block_windows::show_list(cx, block::DEFAULT_LIST_ID),
            DebugOpen::List(id) => block_windows::show_list(cx, *id),
            DebugOpen::NewList => block_windows::create_list(cx),
            DebugOpen::Editor { todo_id, mode } => {
                editor::open(cx, None, *todo_id, *mode);
            }
            DebugOpen::Subtask { subtask_id, mode } => {
                subtask::open(cx, None, *subtask_id, *mode);
            }
            DebugOpen::Settings(tab) => {
                settings::open(cx, None, *tab);
            }
            DebugOpen::Completed => {
                completed::open(cx, None, block::DEFAULT_LIST_ID);
            }
            DebugOpen::Changelog => {
                changelog::open_all(cx, None);
            }
            DebugOpen::Update => {
                update::open(cx, None);
            }
            DebugOpen::Notification { todo_id } => {
                let todo = todo_id.and_then(|id| {
                    crate::state::AppState::global(cx)
                        .read(cx)
                        .todo(id)
                        .cloned()
                });
                let content = match todo {
                    Some(todo) => notification::NotificationContent::from(&todo),
                    None => notification::NotificationContent {
                        todo_id: *todo_id,
                        title: "待办提醒".into(),
                        description: mini_todo_core::reminder::DEFAULT_BODY.into(),
                        color: None,
                        notify_at: None,
                        notify_before: 0,
                        repeat_enabled: false,
                        list_id: None,
                    },
                };
                notification::open(cx, content);
            }
            DebugOpen::Fence(id) => {
                fence::open(cx, *id);
            }
            DebugOpen::Gallery => {
                gallery::open(cx);
            }
            DebugOpen::Calendar => block_windows::set_calendar_visible(cx, true),
            DebugOpen::NewFence => {
                fence::tray_create_fence(cx);
            }
            DebugOpen::Toast(kind, text) => {
                if let Some(main) = WindowManager::default_list(cx) {
                    crate::ui::message::show_in(main, cx, *kind, text.clone());
                }
            }
            DebugOpen::Confirm(title, message) => {
                if let Some(main) = WindowManager::default_list(cx) {
                    let options =
                        crate::ui::message_box::ConfirmOptions::new(title.clone(), message.clone());
                    let _ = cx.update_window(main, |_, window, cx| {
                        crate::ui::message_box::confirm(
                            window,
                            cx,
                            options,
                            |confirmed, window, cx| {
                                log::info!("[debug] 确认框结果: {confirmed}");
                                crate::ui::message::info(
                                    window,
                                    cx,
                                    if confirmed { "已确认" } else { "已取消" },
                                );
                            },
                        );
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_open_spec_parsing() {
        let items = parse_debug_open(
            "main, editor:1:view,editor:new,editor:5:edit,subtask:3:edit,subtask:4,settings:general,settings,completed,notification:1,notification,fence:2,bogus,editor:x",
        );
        assert_eq!(
            items,
            vec![
                DebugOpen::Main,
                DebugOpen::Editor {
                    todo_id: Some(1),
                    mode: editor::EditorMode::View
                },
                DebugOpen::Editor {
                    todo_id: None,
                    mode: editor::EditorMode::Edit
                },
                DebugOpen::Editor {
                    todo_id: Some(5),
                    mode: editor::EditorMode::Edit
                },
                DebugOpen::Subtask {
                    subtask_id: 3,
                    mode: subtask::SubtaskMode::Edit
                },
                DebugOpen::Subtask {
                    subtask_id: 4,
                    mode: subtask::SubtaskMode::View
                },
                DebugOpen::Settings(settings::SettingsTab::General),
                DebugOpen::Settings(settings::SettingsTab::General),
                DebugOpen::Completed,
                DebugOpen::Notification { todo_id: Some(1) },
                DebugOpen::Notification { todo_id: None },
                DebugOpen::Fence(2),
            ]
        );
        assert_eq!(
            parse_debug_open("settings:data"),
            vec![DebugOpen::Settings(settings::SettingsTab::Data)]
        );
        assert_eq!(
            parse_debug_open("fence:new,fence:3"),
            vec![DebugOpen::NewFence, DebugOpen::Fence(3)]
        );
        assert_eq!(
            parse_debug_open("list:new,list:1731000000000123,list:x,calendar,changelog,update"),
            vec![
                DebugOpen::NewList,
                DebugOpen::List(1_731_000_000_000_123),
                DebugOpen::Calendar,
                DebugOpen::Changelog,
                DebugOpen::Update
            ]
        );
        assert_eq!(
            parse_debug_open(
                "toast:error:同步失败：网络错误,confirm:删除确认:确定要删除待办\"a\"吗？,toast:bad:x"
            ),
            vec![
                DebugOpen::Toast(
                    crate::ui::message::MessageKind::Error,
                    "同步失败：网络错误".into()
                ),
                DebugOpen::Confirm("删除确认".into(), "确定要删除待办\"a\"吗？".into()),
            ]
        );
    }

    #[test]
    fn centered_on_whole_monitor() {
        let monitor = MonitorInfo {
            display_id: DisplayId::new(1),
            rect: platform::PhysRect::new(0, 0, 2880, 1620),
            work: platform::PhysRect::new(0, 0, 2880, 1560),
            scale: 1.5,
            primary: true,
        };
        // 逻辑 1920×1080，1080×600 居中 → (420, 240)
        let bounds = centered_bounds(Some(&monitor), None, logical_size(1080., 600.));
        assert_eq!(bounds.origin, point(px(420.), px(240.)));
        // 没有显示器：以打开方为中心
        let opener = Bounds::new(point(px(100.), px(100.)), logical_size(380., 600.));
        let bounds = centered_bounds(None, Some(opener), logical_size(680., 560.));
        assert_eq!(bounds.origin, point(px(-50.), px(120.)));
    }

    #[test]
    fn client_target_uses_explicit_rect_or_the_target_display_scale() {
        let primary = MonitorInfo {
            display_id: DisplayId::new(1),
            rect: platform::PhysRect::new(0, 0, 1920, 1080),
            work: platform::PhysRect::new(0, 0, 1920, 1032),
            scale: 1.0,
            primary: true,
        };
        let second = MonitorInfo {
            display_id: DisplayId::new(2),
            rect: platform::PhysRect::new(1920, 0, 2880, 1620),
            work: platform::PhysRect::new(1920, 0, 2880, 1560),
            scale: 1.5,
            primary: false,
        };
        let monitors = vec![primary.clone(), second.clone()];
        // 主窗口无记录：主显示器居中 380×600 → 客户区 (770, 240)（e2e 期望 y = 240，GPUI 直接建出来是 236）
        let mut spec = WindowSpec::new(
            "Mini Todo",
            centered_bounds(Some(&primary), None, logical_size(380., 600.)),
        );
        assert_eq!(
            client_target(&spec, &monitors),
            PhysRect::new(770, 240, 380, 600)
        );
        // 指定显示器：按它的缩放换算
        spec.bounds = centered_bounds(Some(&second), None, logical_size(1080., 600.));
        spec.display_id = Some(second.display_id);
        assert_eq!(
            client_target(&spec, &monitors),
            PhysRect::new(2550, 360, 1620, 900)
        );
        // 显式给出的物理客户区优先（收纳箱 / 按屏幕配置恢复的主窗口）
        spec.client_rect = Some(PhysRect::new(3000, 100, 552, 504));
        assert_eq!(
            client_target(&spec, &monitors),
            PhysRect::new(3000, 100, 552, 504)
        );
    }
}
