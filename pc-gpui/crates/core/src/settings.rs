//! 应用设置项与屏幕配置（原 `commands/settings_cmd.rs` + `commands/window.rs` 中只读写数据库的部分）。
//!
//! 每个设置函数只读 / 写自己那一个（或一组）键，全部经 `db::settings_kv`（值没变时不刷新 `updated_at`，
//! 不触发设置重新同步）。窗口侧的副作用（固定 / 嵌入切换、贴边隐藏状态、置顶）不在这里：调用方写完键后
//! 自己处理，见 [`crate::window_logic`]。
//!
//! 屏幕组合 ID（[`screen_config_id_for_monitors`]）：单屏与旧版 `screen_config_id_of` 逐字一致，
//! 多屏纳入显示器相对位置关系（左 / 右 / 上 / 下）与主屏标记，区分分辨率相同但物理排列不同的多屏环境。

use crate::db::settings_kv::{
    self, get_bool_setting, get_setting_or, set_bool_setting, set_setting as kv_set_setting,
};
use crate::db::{
    AppSettings, Database, SaveScreenConfigRequest, ScreenConfig, DEFAULT_WINDOW_BG_ALPHA,
    DEFAULT_WINDOW_BG_COLOR,
};
use serde::Serialize;

// ============================================================================
// 白名单设置（原前端 get_setting / set_setting）
// ============================================================================

/// 可以按键名直接读写的设置（白名单 + 合法取值）。
///
/// 只开放没有副作用的界面偏好；WebDAV 密码、同步基准、窗口几何等由专用函数维护的键一律不开放。
const FRONTEND_SETTINGS: [(&str, &[&str]); 1] = [("view_mode", &["list", "quadrant"])];

fn frontend_setting_values(key: &str) -> Result<&'static [&'static str], String> {
    FRONTEND_SETTINGS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, values)| *values)
        .ok_or_else(|| format!("不允许直接读写设置项：{}", key))
}

/// 读取白名单内的单个设置项（目前只有 `view_mode`）；键不存在返回 `None`（`get_setting`）
pub fn get_setting(db: &Database, key: &str) -> Result<Option<String>, String> {
    frontend_setting_values(key)?;
    db.with_connection(|conn| settings_kv::get_setting(conn, key))
        .map_err(|e| e.to_string())
}

/// 写入白名单内的单个设置项（目前只有 `view_mode`）；取值不合法时报错（`set_setting`）
pub fn set_setting(db: &Database, key: &str, value: &str) -> Result<(), String> {
    if !frontend_setting_values(key)?.contains(&value) {
        return Err(format!("设置项 {} 的取值不合法：{}", key, value));
    }
    db.with_connection(|conn| kv_set_setting(conn, key, value).map(|_| ()))
        .map_err(|e| e.to_string())
}

/// 列表 / 四象限视图（`todoStore.loadViewMode`）：库里没有或取值不合法时为 `"list"`
pub fn view_mode(db: &Database) -> String {
    match get_setting(db, "view_mode") {
        Ok(Some(mode)) if mode == "list" || mode == "quadrant" => mode,
        _ => "list".to_string(),
    }
}

/// 保存视图模式（`todoStore.saveViewMode`），只接受 `list` / `quadrant`
pub fn set_view_mode(db: &Database, mode: &str) -> Result<(), String> {
    set_setting(db, "view_mode", mode)
}

// ============================================================================
// 字体 / 通知类型（原 settings_cmd.rs）
// ============================================================================

/// 系统字体族列表（DirectWrite 枚举，排序去重；非 Windows 为空）（`get_system_fonts`）
pub fn system_fonts() -> Result<Vec<String>, String> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Graphics::DirectWrite::*;

        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWrite factory: {e}"))?;

            let mut collection = None;
            factory
                .GetSystemFontCollection(&mut collection, false)
                .map_err(|e| format!("Font collection: {e}"))?;
            let collection = collection.ok_or("No font collection")?;

            let count = collection.GetFontFamilyCount();
            let mut families = Vec::with_capacity(count as usize);

            for i in 0..count {
                let Ok(family) = collection.GetFontFamily(i) else {
                    continue;
                };
                let Ok(names) = family.GetFamilyNames() else {
                    continue;
                };
                let len = names.GetStringLength(0).unwrap_or(0);
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; (len + 1) as usize];
                if names.GetString(0, &mut buf).is_ok() {
                    if let Ok(name) = String::from_utf16(&buf[..len as usize]) {
                        families.push(name);
                    }
                }
            }

            families.sort_unstable();
            families.dedup();
            Ok(families)
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        Ok(vec![])
    }
}

/// 待办字体（空串 = 跟随默认）（`get_todo_font_family`）
pub fn font_family(db: &Database) -> Result<String, String> {
    db.with_connection(|conn| {
        Ok(settings_kv::get_setting(conn, "todo_font_family")?.unwrap_or_default())
    })
    .map_err(|e| e.to_string())
}

/// `set_todo_font_family`
pub fn set_font_family(db: &Database, font_family: &str) -> Result<(), String> {
    db.with_connection(|conn| kv_set_setting(conn, "todo_font_family", font_family).map(|_| ()))
        .map_err(|e| e.to_string())
}

/// 待办字号（默认 14）（`get_todo_font_size`）
pub fn font_size(db: &Database) -> Result<i32, String> {
    db.with_connection(|conn| {
        Ok(settings_kv::get_setting(conn, "todo_font_size")?
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(14))
    })
    .map_err(|e| e.to_string())
}

/// 字号夹到 12~20 后保存（`set_todo_font_size`）
pub fn set_font_size(db: &Database, font_size: i32) -> Result<(), String> {
    let size = font_size.clamp(12, 20);
    db.with_connection(|conn| kv_set_setting(conn, "todo_font_size", &size.to_string()).map(|_| ()))
        .map_err(|e| e.to_string())
}

/// 通知类型：`system`（系统通知，默认）/ `app`（应用内通知窗口）（`get_notification_type`）
pub fn notification_type(db: &Database) -> Result<String, String> {
    db.with_connection(|conn| Ok(get_setting_or(conn, "notification_type", "system")))
        .map_err(|e| e.to_string())
}

/// 非 `system` / `app` 一律存 `system`（`set_notification_type`）
pub fn set_notification_type(db: &Database, notification_type: &str) -> Result<(), String> {
    let valid_type = match notification_type {
        "system" | "app" => notification_type,
        _ => "system",
    };
    db.with_connection(|conn| kv_set_setting(conn, "notification_type", valid_type).map(|_| ()))
        .map_err(|e| e.to_string())
}

// ============================================================================
// 窗口相关设置（原 window.rs 中只写键的部分）
// ============================================================================

/// 窗口侧轮询要用的运行时偏好（原 `reload_runtime_prefs` 读取的两个键）。
///
/// 启动、手动导入、同步应用了远端设置（`SyncReport::settings_applied`）、[`save_window_settings`] 之后，
/// 调用方重新读取它并刷新自己的缓存（贴边隐藏状态机见 [`crate::window_logic::apply_runtime_prefs`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimePrefs {
    /// 贴边唤起时临时置顶（默认 true）
    pub top_on_wake: bool,
    /// 固定模式贴边自动隐藏（默认 true，只在经典固定模式下生效）
    pub auto_hide_enabled: bool,
}

/// 读取 [`RuntimePrefs`]；读库失败时按默认值（都为 true）
pub fn runtime_prefs(db: &Database) -> RuntimePrefs {
    let (top_on_wake, auto_hide_enabled) = db
        .with_connection(|conn| {
            Ok((
                get_bool_setting(conn, "top_on_wake", true),
                get_bool_setting(conn, "auto_hide_enabled", true),
            ))
        })
        .unwrap_or((true, true));
    RuntimePrefs {
        top_on_wake,
        auto_hide_enabled,
    }
}

/// 主窗口保存窗口状态（原 `save_settings`，旧前端 `appStore.saveWindowState`）：一个事务内写入
/// `is_fixed` / `fixed_embed_desktop` / `window_position` / `window_size` / `auto_hide_enabled` /
/// `top_on_wake` / `window_bg_color` / `window_bg_alpha` / `text_theme`，值没变的键不刷新 `updated_at`
/// （否则每次挪窗口都把参与同步的设置版本推到"现在"）。不写 `show_calendar` / `view_mode` /
/// `notification_type`。
///
/// 调用方必须先读出各键的真值再填 `settings`（否则把 `top_on_wake` / `fixed_embed_desktop` 刷成默认值），
/// 写完后刷新 [`RuntimePrefs`]。设置窗口里绝不能调用它（会把设置窗口的几何存成主窗口的）。
pub fn save_window_settings(db: &Database, settings: &AppSettings) -> Result<(), String> {
    db.with_transaction(|tx| -> rusqlite::Result<()> {
        set_bool_setting(tx, "is_fixed", settings.is_fixed)?;
        set_bool_setting(tx, "fixed_embed_desktop", settings.fixed_embed_desktop)?;
        if let Some(pos) = &settings.window_position {
            let pos_json = serde_json::to_string(pos).unwrap_or_default();
            kv_set_setting(tx, "window_position", &pos_json)?;
        }
        if let Some(size) = &settings.window_size {
            let size_json = serde_json::to_string(size).unwrap_or_default();
            kv_set_setting(tx, "window_size", &size_json)?;
        }
        set_bool_setting(tx, "auto_hide_enabled", settings.auto_hide_enabled)?;
        set_bool_setting(tx, "top_on_wake", settings.top_on_wake)?;
        kv_set_setting(tx, "window_bg_color", &settings.window_bg_color)?;
        kv_set_setting(tx, "window_bg_alpha", &settings.window_bg_alpha.to_string())?;
        kv_set_setting(tx, "text_theme", &settings.text_theme)?;
        Ok(())
    })
    .map_err(|e| e.to_string())
}

/// 文本主题（默认 `"dark"`）。该键描述的是文字颜色：`"light"` 表示浅色文字，即「深色主题开启」
/// （`get_text_theme`）
pub fn text_theme(db: &Database) -> Result<String, String> {
    db.with_connection(|conn| Ok(get_setting_or(conn, "text_theme", "dark")))
        .map_err(|e| e.to_string())
}

/// 只写 `text_theme`（`set_text_theme`）
pub fn set_text_theme(db: &Database, theme: &str) -> Result<(), String> {
    db.with_connection(|conn| kv_set_setting(conn, "text_theme", theme).map(|_| ()))
        .map_err(|e| e.to_string())
}

/// 「固定模式时，嵌入桌面中」；缺键（旧库）按 false（`get_fixed_embed_desktop`）
pub fn fixed_embed_desktop(db: &Database) -> bool {
    db.with_connection(|conn| Ok(get_bool_setting(conn, "fixed_embed_desktop", false)))
        .unwrap_or(false)
}

/// 只写 `fixed_embed_desktop`（`set_fixed_embed_desktop` 的写键部分）。
///
/// 调用方随后：Windows 上已处于经典固定且 `enabled` → 切到嵌入桌面；处于嵌入桌面且 `!enabled` →
/// 切回经典固定；其它情况只记住偏好。非 Windows 只记住偏好。
pub fn set_fixed_embed_desktop(db: &Database, enabled: bool) -> Result<(), String> {
    db.with_connection(|conn| set_bool_setting(conn, "fixed_embed_desktop", enabled).map(|_| ()))
        .map_err(|e| e.to_string())
}

/// 贴边自动隐藏开关（默认 true）（`get_auto_hide_enabled`）
pub fn auto_hide_enabled(db: &Database) -> bool {
    db.with_connection(|conn| Ok(get_bool_setting(conn, "auto_hide_enabled", true)))
        .unwrap_or(true)
}

/// 只写 `auto_hide_enabled`（`set_auto_hide_enabled` 的写键部分；状态机见
/// [`crate::window_logic::AutoHideState::set_enabled`]）
pub fn set_auto_hide_enabled(db: &Database, enabled: bool) -> Result<(), String> {
    db.with_connection(|conn| set_bool_setting(conn, "auto_hide_enabled", enabled).map(|_| ()))
        .map_err(|e| e.to_string())
}

/// 贴边唤起时临时置顶（默认 true）（`get_top_on_wake`）
pub fn top_on_wake(db: &Database) -> bool {
    db.with_connection(|conn| Ok(get_bool_setting(conn, "top_on_wake", true)))
        .unwrap_or(true)
}

/// 只写 `top_on_wake`（`set_top_on_wake` 的写键部分；关闭时调用方立即撤销置顶）
pub fn set_top_on_wake(db: &Database, enabled: bool) -> Result<(), String> {
    db.with_connection(|conn| set_bool_setting(conn, "top_on_wake", enabled).map(|_| ()))
        .map_err(|e| e.to_string())
}

/// 窗口底色与背景透明度（仅深色主题下生效）
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowBackground {
    pub color: String,
    pub alpha: f64,
}

/// 读 `window_bg_color`（默认 `#000000`）/ `window_bg_alpha`（默认 0.45）（`get_window_background`）
pub fn window_background(db: &Database) -> Result<WindowBackground, String> {
    db.with_connection(|conn| {
        let color = get_setting_or(conn, "window_bg_color", DEFAULT_WINDOW_BG_COLOR);
        let alpha = get_setting_or(conn, "window_bg_alpha", "")
            .parse::<f64>()
            .unwrap_or(DEFAULT_WINDOW_BG_ALPHA);
        Ok(WindowBackground { color, alpha })
    })
    .map_err(|e| e.to_string())
}

/// 一个事务写两键，透明度夹到 0~1（`set_window_background`）
pub fn set_window_background(db: &Database, color: &str, alpha: f64) -> Result<(), String> {
    let alpha = alpha.clamp(0.0, 1.0);
    db.with_transaction(|tx| -> rusqlite::Result<()> {
        kv_set_setting(tx, "window_bg_color", color)?;
        kv_set_setting(tx, "window_bg_alpha", &alpha.to_string())?;
        Ok(())
    })
    .map_err(|e| e.to_string())
}

/// 是否显示日历（默认 false）（`get_show_calendar`）
pub fn show_calendar(db: &Database) -> Result<bool, String> {
    db.with_connection(|conn| Ok(get_bool_setting(conn, "show_calendar", false)))
        .map_err(|e| e.to_string())
}

/// `set_show_calendar`
pub fn set_show_calendar(db: &Database, show: bool) -> Result<(), String> {
    db.with_connection(|conn| set_bool_setting(conn, "show_calendar", show).map(|_| ()))
        .map_err(|e| e.to_string())
}

// ============================================================================
// 本机上次运行的版本（更新日志弹窗，设备本地）
// ============================================================================

/// 本机上次运行的程序版本（app 的更新日志弹窗据此判断"升级后第一次运行"）。
///
/// **设备本地**（同 v29 的 `fence_onedrive_notice_shown`）：不进 `AppSettings`、不进 `SYNCED_SETTING_KEYS`、不导出不同步——
/// 每台电脑各自升级、各自弹一次。没有迁移：键不存在 = 还没记录过（新装，或从没有这个键的旧版本升上来）。
pub const LAST_RUN_VERSION_KEY: &str = "last_run_version";

/// 本机上次运行的版本（[`LAST_RUN_VERSION_KEY`]）；键不存在或是空串时 `None`
pub fn last_run_version(db: &Database) -> Result<Option<String>, String> {
    db.with_connection(|conn| settings_kv::get_setting(conn, LAST_RUN_VERSION_KEY))
        .map(|value| {
            value
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        })
        .map_err(|e| e.to_string())
}

/// 记下本机这次运行的版本（值没变时不写）
pub fn set_last_run_version(db: &Database, version: &str) -> Result<(), String> {
    db.with_connection(|conn| kv_set_setting(conn, LAST_RUN_VERSION_KEY, version).map(|_| ()))
        .map_err(|e| e.to_string())
}

// ============================================================================
// 屏幕组合 ID 与屏幕配置（screen_configs）
// ============================================================================

/// 无显示器信息时的屏幕组合 ID
pub const UNKNOWN_SCREEN_CONFIG: &str = "unknown";

/// 屏幕配置自定义名称最大长度（字符数）
pub const MAX_SCREEN_CONFIG_NAME_CHARS: usize = 50;

/// 一块显示器的布局信息（用来计算包含空间排布与主屏信息的屏幕组合 ID）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenMonitor {
    /// 同一套左上原点坐标系下的显示器左上角（用于计算相对位置；Windows / Linux = 物理像素，
    /// macOS = 统一系数换算后的全局坐标）
    pub x: i32,
    pub y: i32,
    /// 同一坐标系下的显示器宽 / 高（用于算相对位置；Windows / Linux 等于 `width` / `height`）
    pub layout_width: i32,
    pub layout_height: i32,
    /// 物理像素宽（用于标识与展示；macOS 按各屏自身缩放算，与旧版一致）
    pub width: u32,
    /// 物理像素高
    pub height: u32,
    /// 该屏缩放比例（1.0 = 100%）
    pub scale: f64,
    /// 是否为主显示器
    pub primary: bool,
}

impl ScreenMonitor {
    /// 布局坐标与物理像素使用同一套单位（Windows / Linux）时的便捷构造
    pub fn new(x: i32, y: i32, width: u32, height: u32, scale: f64, primary: bool) -> Self {
        Self {
            x,
            y,
            layout_width: width.min(i32::MAX as u32) as i32,
            layout_height: height.min(i32::MAX as u32) as i32,
            width,
            height,
            scale,
            primary,
        }
    }
}

/// 旧版屏幕组合 ID：`{显示器数量}_{宽}x{高}@{缩放%}_…`（不区分相对位置与主屏，与旧版前端
/// `appStore.generateScreenConfigId()` 逐字一致；用于兼容旧记录的自动迁移认领与单屏格式）。
///
/// - 输入为显示器的枚举顺序：（物理像素宽, 高, 缩放比例）。旧版取的是 tao `available_monitors()`，即
///   `EnumDisplayMonitors` 的顺序
/// - 缩放% = `round(scale × 100)`：缩放比例为正数，Rust `f64::round`（逢半远离零）与 JS `Math.round`
///   （逢半向 +∞）结果相同
/// - 按像素面积降序；稳定排序，同面积保持枚举顺序（与 JS `Array.prototype.sort` 一致）
/// - 没有显示器时为 `unknown`
pub fn screen_config_id_of(monitors: &[(u32, u32, f64)]) -> String {
    if monitors.is_empty() {
        return UNKNOWN_SCREEN_CONFIG.to_string();
    }
    let mut infos: Vec<(u32, u32, i64)> = monitors
        .iter()
        .map(|&(w, h, scale)| (w, h, (scale * 100.0).round() as i64))
        .collect();
    // sort_by_key 是稳定排序
    infos.sort_by_key(|&(w, h, _)| std::cmp::Reverse(u64::from(w) * u64::from(h)));
    let parts: Vec<String> = infos
        .iter()
        .map(|(w, h, scale)| format!("{w}x{h}@{scale}"))
        .collect();
    format!("{}_{}", monitors.len(), parts.join("_"))
}

/// 沿单轴计算各区间的严格先后秩（DAG 最长路径长度）：
/// 区间 `a` 严格在 `b` 前面，当且仅当 `center(a) < center(b)` 且重叠度小于较短区间长度的 20%。
/// 这样左右并排时轻微拖动上下对齐高度不会改变相对槽位，且不会受倒 T 形等多行跨列排布的传递合并影响。
fn axis_ranks(intervals: &[(i64, i64)]) -> Vec<i32> {
    let n = intervals.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| {
        let (s, e) = intervals[i];
        (s + e, s, e)
    });
    let mut ranks = vec![0i32; n];
    for pos in 0..n {
        let cur = order[pos];
        let (cs, ce) = intervals[cur];
        let clen = (ce - cs).max(1);
        let mut best = 0i32;
        for &prev in &order[..pos] {
            let (ps, pe) = intervals[prev];
            if ps + pe >= cs + ce {
                continue;
            }
            let plen = (pe - ps).max(1);
            let overlap = (pe.min(ce) - ps.max(cs)).max(0);
            let min_len = plen.min(clen);
            if overlap * 5 < min_len {
                best = best.max(ranks[prev] + 1);
            }
        }
        ranks[cur] = best;
    }
    ranks
}

/// 带空间相对位置与主屏标记的屏幕组合 ID：
/// - 0 块屏：`unknown`
/// - 1 块屏：`1_{W}x{H}@{scale%}`（与旧格式逐字一致，单屏用户零影响）
/// - 多屏：`{n}_{W}x{H}@{scale%}@{col},{row}[p]_…`
///   - `(col, row)` 是相对主屏的拓扑槽位（例如主屏为 `0,0p`，左侧屏为 `-1,0`，右侧屏为 `1,0`，上方屏为 `0,-1`）
///   - 容忍系统显示设置里的微小对齐偏移（如副屏上下错开几十像素仍属同一行）
///   - 按物理位置 `(col, row)`（左→右、上→下）确定性排序，不受系统枚举顺序影响
pub fn screen_config_id_for_monitors(monitors: &[ScreenMonitor]) -> String {
    match monitors {
        [] => return UNKNOWN_SCREEN_CONFIG.to_string(),
        [m] => {
            let scale = (m.scale * 100.0).round() as i64;
            return format!("1_{}x{}@{scale}", m.width, m.height);
        }
        _ => {}
    }

    let x_intervals: Vec<(i64, i64)> = monitors
        .iter()
        .map(|m| {
            let x = i64::from(m.x);
            let w = i64::from(m.layout_width.max(1));
            (x, x + w)
        })
        .collect();
    let y_intervals: Vec<(i64, i64)> = monitors
        .iter()
        .map(|m| {
            let y = i64::from(m.y);
            let h = i64::from(m.layout_height.max(1));
            (y, y + h)
        })
        .collect();
    let rank_x = axis_ranks(&x_intervals);
    let rank_y = axis_ranks(&y_intervals);

    // 选出基准主屏：优先 `primary == true`，其次原点 (0, 0)，最后按空间顺序第一块
    let primary_idx = monitors
        .iter()
        .enumerate()
        .min_by_key(|&(i, m)| {
            (
                !m.primary,
                !(m.x == 0 && m.y == 0),
                rank_x[i],
                rank_y[i],
                m.x,
                m.y,
            )
        })
        .map(|(i, _)| i)
        .unwrap_or(0);

    let px = rank_x[primary_idx];
    let py = rank_y[primary_idx];

    struct Entry {
        col: i32,
        row: i32,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        scale_pct: i64,
        primary: bool,
    }

    let mut entries: Vec<Entry> = monitors
        .iter()
        .enumerate()
        .map(|(i, m)| Entry {
            col: rank_x[i] - px,
            row: rank_y[i] - py,
            x: m.x,
            y: m.y,
            width: m.width,
            height: m.height,
            scale_pct: (m.scale * 100.0).round() as i64,
            primary: i == primary_idx,
        })
        .collect();

    entries.sort_by_key(|e| {
        (
            e.col,
            e.row,
            e.x,
            e.y,
            std::cmp::Reverse(u64::from(e.width) * u64::from(e.height)),
            e.width,
            e.height,
            e.scale_pct,
            !e.primary,
        )
    });

    let parts: Vec<String> = entries
        .iter()
        .map(|e| {
            let suffix = if e.primary { "p" } else { "" };
            format!(
                "{}x{}@{}@{},{}{suffix}",
                e.width, e.height, e.scale_pct, e.col, e.row
            )
        })
        .collect();
    format!("{}_{}", monitors.len(), parts.join("_"))
}

/// 当前屏幕组合 ID：[`screen_config_id_of`]，debug 构建下可被 `MINI_TODO_SCREEN_ID_FILE` 覆盖
/// （文件内容去首尾空白后非空才生效；e2e 用它模拟显示器组合变化，release 构建忽略）
pub fn screen_config_id(monitors: &[(u32, u32, f64)]) -> String {
    #[cfg(debug_assertions)]
    if let Some(id) = dev_screen_id_override() {
        return id;
    }
    screen_config_id_of(monitors)
}

/// 带空间拓扑信息的当前屏幕组合 ID，同时返回是否命中了 debug 覆盖（命中时不触发旧组合自动迁移）
pub fn screen_config_id_from_layout(monitors: &[ScreenMonitor]) -> (String, bool) {
    #[cfg(debug_assertions)]
    if let Some(id) = dev_screen_id_override() {
        return (id, true);
    }
    (screen_config_id_for_monitors(monitors), false)
}

/// 开发专用（**仅 debug 构建**）的屏幕组合 ID 覆盖
#[cfg(debug_assertions)]
fn dev_screen_id_override() -> Option<String> {
    const DEV_SCREEN_ID_FILE_ENV: &str = "MINI_TODO_SCREEN_ID_FILE";
    let path = std::env::var_os(DEV_SCREEN_ID_FILE_ENV).filter(|v| !v.is_empty())?;
    let text = std::fs::read_to_string(path).ok()?;
    let id = text.trim();
    (!id.is_empty()).then(|| id.to_string())
}

/// 解析后的单块显示器段
struct ParsedMonitor<'a> {
    res: &'a str,
    scale: &'a str,
    slot: Option<(i32, i32, bool)>,
}

fn parse_slot(raw: &str) -> Option<(i32, i32, bool)> {
    let (coords, primary) = match raw.strip_suffix('p') {
        Some(rest) => (rest, true),
        None => (raw, false),
    };
    let (col, row) = coords.split_once(',')?;
    Some((col.parse().ok()?, row.parse().ok()?, primary))
}

fn parse_config_segments(config_id: &str) -> Option<(&str, Vec<ParsedMonitor<'_>>)> {
    let mut parts = config_id.split('_');
    let count = parts.next()?;
    let items: Vec<ParsedMonitor<'_>> = parts
        .map(|p| {
            let mut it = p.split('@');
            let res = it.next().unwrap_or("");
            let scale = it.next().unwrap_or("undefined");
            let slot = it.next().and_then(parse_slot);
            ParsedMonitor { res, scale, slot }
        })
        .collect();
    (!items.is_empty()).then_some((count, items))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayoutAxis {
    /// 旧格式或单屏，无位置信息
    None,
    /// 所有显示器在同一行（左→右）
    Horizontal,
    /// 所有显示器在同一列（上→下）
    Vertical,
    /// 二维排布（同时存在多列和多行）
    Grid,
}

fn detect_layout_axis(monitors: &[ParsedMonitor<'_>]) -> LayoutAxis {
    if monitors.len() < 2 || !monitors.iter().all(|m| m.slot.is_some()) {
        return LayoutAxis::None;
    }
    let first = monitors[0].slot.unwrap();
    let same_row = monitors.iter().all(|m| m.slot.unwrap().1 == first.1);
    let same_col = monitors.iter().all(|m| m.slot.unwrap().0 == first.0);
    match (same_row, same_col) {
        (true, false) => LayoutAxis::Horizontal,
        (false, true) => LayoutAxis::Vertical,
        (true, true) => LayoutAxis::None,
        (false, false) => LayoutAxis::Grid,
    }
}

fn slot_direction_label(col: i32, row: i32, primary: bool) -> Option<&'static str> {
    if primary {
        return Some("主");
    }
    match (col.signum(), row.signum()) {
        (-1, 0) => Some("左"),
        (1, 0) => Some("右"),
        (0, -1) => Some("上"),
        (0, 1) => Some("下"),
        (-1, -1) => Some("左上"),
        (1, -1) => Some("右上"),
        (-1, 1) => Some("左下"),
        (1, 1) => Some("右下"),
        _ => None,
    }
}

/// 屏幕配置的默认显示名：
/// - `unknown` → 「未知配置」、`legacy` → 「旧版配置」
/// - 单屏 / 旧格式：`"{n}屏: {W}x{H} ({scale}%) + …"`（与旧版逐字一致）
/// - 新多屏格式：按物理顺序展示并标出主屏与排列方向，如
///   `"2屏 (左→右): 2560x1440 (100%) + 2560x1600 (125%, 主)"`
pub fn screen_config_display_name(config_id: &str) -> String {
    match config_id {
        "unknown" => return "未知配置".to_string(),
        "legacy" => return "旧版配置".to_string(),
        _ => {}
    }
    let Some((count, monitors)) = parse_config_segments(config_id) else {
        return format!("{config_id}屏: ");
    };
    let axis = detect_layout_axis(&monitors);
    let formatted: Vec<String> = monitors
        .iter()
        .map(|m| match (axis, m.slot) {
            (LayoutAxis::Horizontal | LayoutAxis::Vertical, Some((_, _, true))) => {
                format!("{} ({}%, 主)", m.res, m.scale)
            }
            (LayoutAxis::Grid, Some((col, row, primary))) => {
                match slot_direction_label(col, row, primary) {
                    Some(tag) => format!("{} ({}%, {tag})", m.res, m.scale),
                    None => format!("{} ({}%)", m.res, m.scale),
                }
            }
            (LayoutAxis::None, Some((_, _, true))) => format!("{} ({}%, 主)", m.res, m.scale),
            _ => format!("{} ({}%)", m.res, m.scale),
        })
        .collect();
    match axis {
        LayoutAxis::Horizontal => format!("{count}屏 (左→右): {}", formatted.join(" + ")),
        LayoutAxis::Vertical => format!("{count}屏 (上→下): {}", formatted.join(" + ")),
        LayoutAxis::None | LayoutAxis::Grid => format!("{count}屏: {}", formatted.join(" + ")),
    }
}

/// 设置 → 屏幕配置卡片的第二行详情文字（兼容旧格式与新多屏格式）：
/// - `1_1920x1080@100` → `1 个显示器: 1920x1080 100%`
/// - `2_2560x1440@125_1920x1080@100` → `2 个显示器: 2560x1440 125%, 1920x1080 100%`
/// - `2_2560x1440@100@-1,0_2560x1600@125@0,0p` → `2 个显示器 (左→右): 2560x1440 100%, 2560x1600 125% (主)`
pub fn format_screen_config_info(config_id: &str) -> String {
    match config_id {
        "legacy" => return "旧版本迁移的配置".into(),
        "unknown" => return "未知屏幕配置".into(),
        _ => {}
    }
    let Some((count, monitors)) = parse_config_segments(config_id) else {
        return config_id.to_string();
    };
    let axis = detect_layout_axis(&monitors);
    let formatted: Vec<String> = monitors
        .iter()
        .map(|m| match (axis, m.slot) {
            (LayoutAxis::Horizontal | LayoutAxis::Vertical, Some((_, _, true))) => {
                format!("{} {}% (主)", m.res, m.scale)
            }
            (LayoutAxis::Grid, Some((col, row, primary))) => {
                match slot_direction_label(col, row, primary) {
                    Some(tag) => format!("{} {}% ({tag})", m.res, m.scale),
                    None => format!("{} {}%", m.res, m.scale),
                }
            }
            (LayoutAxis::None, Some((_, _, true))) => format!("{} {}% (主)", m.res, m.scale),
            _ => format!("{} {}%", m.res, m.scale),
        })
        .collect();
    match axis {
        LayoutAxis::Horizontal => format!("{count} 个显示器 (左→右): {}", formatted.join(", ")),
        LayoutAxis::Vertical => format!("{count} 个显示器 (上→下): {}", formatted.join(", ")),
        LayoutAxis::None | LayoutAxis::Grid => {
            format!("{count} 个显示器: {}", formatted.join(", "))
        }
    }
}

/// screen_configs 查询列，与 `screen_config_from_row` 的下标一一对应。
///
/// 三处 SELECT 共用一份列表：新增列只改这里和映射函数，不会出现某条查询漏读新列的情况。
const SCREEN_CONFIG_COLUMNS: &str = "id, config_id, display_name, window_x, window_y, \
     window_width, window_height, is_fixed, created_at, updated_at";

fn screen_config_from_row(row: &rusqlite::Row) -> rusqlite::Result<ScreenConfig> {
    Ok(ScreenConfig {
        id: row.get(0)?,
        config_id: row.get(1)?,
        display_name: row.get(2)?,
        window_x: row.get(3)?,
        window_y: row.get(4)?,
        window_width: row.get(5)?,
        window_height: row.get(6)?,
        is_fixed: row.get::<_, i32>(7)? != 0,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

/// 根据屏幕组合 ID 读取保存的主窗口配置（`get_screen_config`）
pub fn get_screen_config(db: &Database, config_id: &str) -> Result<Option<ScreenConfig>, String> {
    db.with_connection(|conn| {
        let result = conn.query_row(
            &format!(
                "SELECT {} FROM screen_configs WHERE config_id = ?",
                SCREEN_CONFIG_COLUMNS
            ),
            [config_id],
            screen_config_from_row,
        );

        match result {
            Ok(config) => Ok(Some(config)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    })
    .map_err(|e| e.to_string())
}

/// 按 `config_id` upsert（已有非空 `display_name` 时保留旧值，不覆盖用户改过的名称），返回保存后的行（`save_screen_config`）
pub fn save_screen_config(
    db: &Database,
    config: &SaveScreenConfigRequest,
) -> Result<ScreenConfig, String> {
    db.with_connection(|conn| {
        conn.execute(
            "INSERT INTO screen_configs
             (config_id, display_name, window_x, window_y, window_width, window_height, is_fixed, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, datetime('now', 'localtime'))
             ON CONFLICT(config_id) DO UPDATE SET
                display_name = COALESCE(NULLIF(display_name, ''), ?2),
                window_x = ?3,
                window_y = ?4,
                window_width = ?5,
                window_height = ?6,
                is_fixed = ?7,
                updated_at = datetime('now', 'localtime')",
            (
                &config.config_id,
                &config.display_name,
                config.window_x,
                config.window_y,
                config.window_width,
                config.window_height,
                if config.is_fixed { 1 } else { 0 },
            ),
        )?;

        conn.query_row(
            &format!(
                "SELECT {} FROM screen_configs WHERE config_id = ?",
                SCREEN_CONFIG_COLUMNS
            ),
            [&config.config_id],
            screen_config_from_row,
        )
    })
    .map_err(|e| e.to_string())
}

/// 确保屏幕组合在 `screen_configs` 里有登记（不存在时补建空几何行，不覆盖已有记录，也不写窗口布局）。
/// 运行时切到新的屏幕组合后调用，让设置 → 屏幕配置立刻列出当前组合、可直接重命名。
pub fn ensure_screen_config(db: &Database, config_id: &str) -> Result<(), String> {
    if config_id.is_empty() || config_id == UNKNOWN_SCREEN_CONFIG {
        return Ok(());
    }
    let display_name = screen_config_display_name(config_id);
    db.with_connection(|conn| {
        conn.execute(
            "INSERT OR IGNORE INTO screen_configs
             (config_id, display_name, window_x, window_y, window_width, window_height, is_fixed, updated_at)
             VALUES (?1, ?2, 0, 0, 0, 0, 0, datetime('now', 'localtime'))",
            (config_id, &display_name),
        )?;
        Ok(())
    })
    .map_err(|e| e.to_string())
}

fn rect_center_in_monitors(rect: (i32, i32, i32, i32), monitors: &[(i32, i32, i32, i32)]) -> bool {
    let (x, y, w, h) = rect;
    let cx = i64::from(x) + i64::from(w) / 2;
    let cy = i64::from(y) + i64::from(h) / 2;
    monitors.iter().any(|&(mx, my, mw, mh)| {
        let mx = i64::from(mx);
        let my = i64::from(my);
        let mw = i64::from(mw);
        let mh = i64::from(mh);
        cx >= mx && cx < mx + mw && cy >= my && cy < my + mh
    })
}

/// 把旧版无空间顺序的多屏记录（`legacy_id`，如 `2_2560x1600@125_2560x1440@100`）原地认领到新格式 `new_id`：
/// - 单屏、无效 ID、或 `new_id` 已有记录时不做任何事，返回 `Ok(false)`；
/// - `legacy_id` 不存在时返回 `Ok(false)`；
/// - 若给出了 `monitor_rects` 且旧记录里有保存的窗口 / 收纳箱几何，只有全部几何的中心都落在当前显示器范围内
///   才认领——避免用户先在公司打开新版时把家里（左屏负坐标）的旧布局误认领到公司（右屏正坐标）上；
/// - 认领在单个事务里更新 `screen_configs`、`window_layouts`、`fence_layouts`；如果旧的 `display_name`
///   为空或仍是旧自动生成的默认名，一并升级为新默认名，保留用户自定义名称。
pub fn adopt_legacy_screen_config(
    db: &Database,
    legacy_id: &str,
    new_id: &str,
    monitor_rects: &[(i32, i32, i32, i32)],
) -> Result<bool, String> {
    if legacy_id.is_empty()
        || new_id.is_empty()
        || legacy_id == new_id
        || legacy_id == UNKNOWN_SCREEN_CONFIG
        || new_id == UNKNOWN_SCREEN_CONFIG
    {
        return Ok(false);
    }

    let adopted = db
        .with_transaction(|tx| -> rusqlite::Result<bool> {
            let has_id = |id: &str| -> rusqlite::Result<bool> {
                let sc: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM screen_configs WHERE config_id = ?1",
                    [id],
                    |r| r.get(0),
                )?;
                let wl: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM window_layouts WHERE screen_config_id = ?1",
                    [id],
                    |r| r.get(0),
                )?;
                let fl: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM fence_layouts WHERE screen_config_id = ?1",
                    [id],
                    |r| r.get(0),
                )?;
                Ok(sc > 0 || wl > 0 || fl > 0)
            };

            if has_id(new_id)? || !has_id(legacy_id)? {
                return Ok(false);
            }

            if !monitor_rects.is_empty() {
                let mut rects: Vec<(i32, i32, i32, i32)> = Vec::new();
                {
                    let mut stmt = tx.prepare(
                        "SELECT x, y, width, height FROM window_layouts
                         WHERE screen_config_id = ?1 AND width > 0 AND height > 0",
                    )?;
                    let rows = stmt.query_map([legacy_id], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })?;
                    for row in rows {
                        rects.push(row?);
                    }
                }
                {
                    let mut stmt = tx.prepare(
                        "SELECT x, y, width, height FROM fence_layouts
                         WHERE screen_config_id = ?1 AND width > 0 AND height > 0",
                    )?;
                    let rows = stmt.query_map([legacy_id], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })?;
                    for row in rows {
                        rects.push(row?);
                    }
                }
                if rects.is_empty() {
                    let mut stmt = tx.prepare(
                        "SELECT window_x, window_y, window_width, window_height FROM screen_configs
                         WHERE config_id = ?1 AND window_width > 0 AND window_height > 0",
                    )?;
                    let rows = stmt.query_map([legacy_id], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })?;
                    for row in rows {
                        rects.push(row?);
                    }
                }
                if !rects.is_empty()
                    && !rects
                        .iter()
                        .all(|&r| rect_center_in_monitors(r, monitor_rects))
                {
                    return Ok(false);
                }
            }

            let legacy_default = screen_config_display_name(legacy_id);
            let new_default = screen_config_display_name(new_id);
            tx.execute(
                "UPDATE screen_configs
                 SET config_id = ?1,
                     display_name = CASE
                         WHEN display_name IS NULL OR TRIM(display_name) = '' OR display_name = ?3
                         THEN ?2
                         ELSE display_name
                     END
                 WHERE config_id = ?4",
                (new_id, &new_default, &legacy_default, legacy_id),
            )?;
            tx.execute(
                "UPDATE window_layouts SET screen_config_id = ?1 WHERE screen_config_id = ?2",
                (new_id, legacy_id),
            )?;
            tx.execute(
                "UPDATE fence_layouts SET screen_config_id = ?1 WHERE screen_config_id = ?2",
                (new_id, legacy_id),
            )?;
            Ok(true)
        })
        .map_err(|e| e.to_string())?;

    if adopted {
        log::info!("[screen] 已将旧屏幕组合 {legacy_id} 的布局迁移到 {new_id}");
    }
    Ok(adopted)
}

/// 全部屏幕配置，最近更新的在前（`list_screen_configs`）
pub fn list_screen_configs(db: &Database) -> Result<Vec<ScreenConfig>, String> {
    db.with_connection(|conn| {
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM screen_configs ORDER BY updated_at DESC",
            SCREEN_CONFIG_COLUMNS
        ))?;

        let configs = stmt.query_map([], screen_config_from_row)?;

        configs.collect::<Result<Vec<_>, _>>()
    })
    .map_err(|e| e.to_string())
}

/// 删除屏幕配置，连同该屏幕组合下桌面收纳箱的位置记录（`fence_layouts`，PRD R5）与
/// 清单 / 日历窗口的布局（`window_layouts`，v31）
fn delete_screen_config_rows(conn: &rusqlite::Connection, config_id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM screen_configs WHERE config_id = ?",
        [config_id],
    )?;
    conn.execute(
        "DELETE FROM fence_layouts WHERE screen_config_id = ?",
        [config_id],
    )?;
    crate::window_prefs::delete_layouts_for_screen(conn, config_id)?;
    Ok(())
}

/// 删除屏幕配置（连带该组合下收纳箱的位置记录与清单 / 日历窗口的布局）（`delete_screen_config`）
pub fn delete_screen_config(db: &Database, config_id: &str) -> Result<(), String> {
    db.with_transaction(|tx| delete_screen_config_rows(tx, config_id))
        .map_err(|e: rusqlite::Error| e.to_string())
}

/// 改屏幕配置的显示名（`update_screen_config_name`；不刷新 `updated_at`，避免重命名旧配置后列表跳序）
pub fn update_screen_config_name(
    db: &Database,
    config_id: &str,
    display_name: &str,
) -> Result<(), String> {
    let trimmed = display_name.trim();
    if trimmed.chars().count() > MAX_SCREEN_CONFIG_NAME_CHARS {
        return Err(format!(
            "配置名称不能超过 {} 个字",
            MAX_SCREEN_CONFIG_NAME_CHARS
        ));
    }
    let final_name = if trimmed.is_empty() {
        screen_config_display_name(config_id)
    } else {
        trimmed.to_string()
    };
    db.with_connection(|conn| {
        conn.execute(
            "UPDATE screen_configs SET display_name = ?1 WHERE config_id = ?2",
            (&final_name, config_id),
        )?;
        Ok(())
    })
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{WindowPosition, WindowSize};

    // ---- 原 settings_cmd.rs ----

    #[test]
    fn only_whitelisted_settings_are_writable_from_the_frontend() {
        let db = Database::new_in_memory().unwrap();
        set_setting(&db, "view_mode", "quadrant").unwrap();
        assert_eq!(
            db.with_connection(|c| settings_kv::get_setting(c, "view_mode"))
                .unwrap()
                .as_deref(),
            Some("quadrant")
        );
        assert!(set_setting(&db, "view_mode", "grid").is_err());
        for key in ["webdav_password", "webdav_remote_etag", "is_fixed", ""] {
            assert!(set_setting(&db, key, "list").is_err(), "{key}");
            assert!(frontend_setting_values(key).is_err(), "{key}");
            assert!(get_setting(&db, key).is_err(), "{key}");
        }
        assert_eq!(view_mode(&db), "quadrant");
    }

    // ---- 原 window.rs ----

    #[test]
    fn deleting_a_screen_config_also_drops_fence_and_window_layouts_of_that_combination() {
        let db = Database::new_in_memory().unwrap();
        db.with_connection(|conn| {
            conn.execute_batch(
                "INSERT INTO screen_configs (config_id, display_name, window_x, window_y, window_width, window_height, is_fixed, updated_at)
                     VALUES ('1_1920x1080@100', 'a', 0, 0, 380, 600, 0, ''), ('2_3840x2160@150_2560x1600@125', 'b', 0, 0, 380, 600, 0, '');
                 INSERT INTO fences (id, title, folder_name, x, y, width, height, created_at, updated_at)
                     VALUES (1, '收纳箱', '收纳箱', 0, 0, 368, 334, '', '');
                 INSERT INTO fence_layouts (fence_id, screen_config_id, x, y, width, height, updated_at)
                     VALUES (1, '1_1920x1080@100', 0, 0, 368, 334, ''), (1, '2_3840x2160@150_2560x1600@125', 9, 9, 552, 504, '');
                 INSERT INTO window_layouts (window_key, screen_config_id, x, y, width, height, is_fixed, updated_at)
                     VALUES ('list:1', '1_1920x1080@100', 0, 0, 380, 600, 1, ''),
                            ('calendar', '1_1920x1080@100', 380, 0, 600, 600, 1, ''),
                            ('list:1', '2_3840x2160@150_2560x1600@125', 9, 9, 570, 900, 0, '');",
            )?;
            delete_screen_config_rows(conn, "1_1920x1080@100")?;
            let configs: i64 =
                conn.query_row("SELECT COUNT(*) FROM screen_configs", [], |r| r.get(0))?;
            let layouts: Vec<String> = conn
                .prepare("SELECT screen_config_id FROM fence_layouts")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let window_layouts: Vec<(String, String)> = conn
                .prepare("SELECT window_key, screen_config_id FROM window_layouts")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            assert_eq!(configs, 1);
            assert_eq!(layouts, vec!["2_3840x2160@150_2560x1600@125".to_string()]);
            assert_eq!(
                window_layouts,
                vec![(
                    "list:1".to_string(),
                    "2_3840x2160@150_2560x1600@125".to_string()
                )],
                "该组合下全部清单 / 日历窗口的布局一并删除，其它组合不动"
            );
            Ok(())
        })
        .unwrap();
    }

    // ---- settings 写入只在值变化时刷新时间 ----

    #[test]
    fn save_settings_only_touches_changed_keys() {
        let db = Database::new_in_memory().unwrap();
        let mut settings = db
            .with_connection(|c| Ok(crate::data::read_app_settings(c)))
            .unwrap();
        settings.window_position = Some(WindowPosition { x: 10, y: 20 });
        settings.window_size = Some(WindowSize {
            width: 380,
            height: 600,
        });
        save_window_settings(&db, &settings).unwrap();
        db.with_connection(|c| {
            c.execute("UPDATE settings SET updated_at = '2026-01-01 00:00:00'", [])
        })
        .unwrap();
        let version = |db: &Database| db.with_connection(crate::data::settings_version).unwrap();
        assert_eq!(version(&db).as_deref(), Some("2026-01-01 00:00:00"));

        // 只挪了窗口：参与同步的设置版本不变（以前每次挪窗口都会触发设置重传）
        settings.window_position = Some(WindowPosition { x: 11, y: 21 });
        save_window_settings(&db, &settings).unwrap();
        assert_eq!(version(&db).as_deref(), Some("2026-01-01 00:00:00"));
        let position: String = db
            .with_connection(|c| Ok(get_setting_or(c, "window_position", "")))
            .unwrap();
        assert!(position.contains("11"), "{position}");

        // 真的改了设置：版本前进
        settings.top_on_wake = !settings.top_on_wake;
        save_window_settings(&db, &settings).unwrap();
        assert!(version(&db).unwrap().as_str() > "2026-01-01 00:00:00");
    }

    // ---- 新增：只写键的设置函数 ----

    #[test]
    fn single_key_settings_round_trip_with_defaults_and_validation() {
        let db = Database::new_in_memory().unwrap();
        assert_eq!(
            runtime_prefs(&db),
            RuntimePrefs {
                top_on_wake: true,
                auto_hide_enabled: true
            }
        );
        set_top_on_wake(&db, false).unwrap();
        set_auto_hide_enabled(&db, false).unwrap();
        assert_eq!(
            runtime_prefs(&db),
            RuntimePrefs {
                top_on_wake: false,
                auto_hide_enabled: false
            }
        );
        assert!(!top_on_wake(&db) && !auto_hide_enabled(&db));

        assert!(!fixed_embed_desktop(&db));
        set_fixed_embed_desktop(&db, true).unwrap();
        assert!(fixed_embed_desktop(&db));

        assert_eq!(text_theme(&db).unwrap(), "dark");
        set_text_theme(&db, "light").unwrap();
        assert_eq!(text_theme(&db).unwrap(), "light");

        set_window_background(&db, "#123456", 1.7).unwrap();
        assert_eq!(
            window_background(&db).unwrap(),
            WindowBackground {
                color: "#123456".to_string(),
                alpha: 1.0
            }
        );

        assert!(!show_calendar(&db).unwrap());
        set_show_calendar(&db, true).unwrap();
        assert!(show_calendar(&db).unwrap());

        assert_eq!(font_size(&db).unwrap(), 14);
        set_font_size(&db, 99).unwrap();
        assert_eq!(font_size(&db).unwrap(), 20, "夹到 12~20");
        assert_eq!(font_family(&db).unwrap(), "");
        set_font_family(&db, "Microsoft YaHei").unwrap();
        assert_eq!(font_family(&db).unwrap(), "Microsoft YaHei");

        assert_eq!(notification_type(&db).unwrap(), "system");
        set_notification_type(&db, "app").unwrap();
        assert_eq!(notification_type(&db).unwrap(), "app");
        set_notification_type(&db, "bogus").unwrap();
        assert_eq!(notification_type(&db).unwrap(), "system");

        assert_eq!(view_mode(&db), "list");
        assert!(set_view_mode(&db, "grid").is_err());
    }

    #[test]
    fn last_run_version_round_trips_and_stays_device_local() {
        let db = Database::new_in_memory().unwrap();
        // 没有迁移写默认值：键不存在 = 没记录过
        assert_eq!(last_run_version(&db).unwrap(), None);
        let version = |db: &Database| db.with_connection(crate::data::settings_version).unwrap();
        let seq = crate::todo::change_seq(&db).unwrap();
        let block_version = version(&db);

        set_last_run_version(&db, "3.1.0-pre").unwrap();
        assert_eq!(last_run_version(&db).unwrap().as_deref(), Some("3.1.0-pre"));
        set_last_run_version(&db, "3.1.0").unwrap();
        assert_eq!(last_run_version(&db).unwrap().as_deref(), Some("3.1.0"));
        // 空串按没记录
        set_last_run_version(&db, " ").unwrap();
        assert_eq!(last_run_version(&db).unwrap(), None);
        set_last_run_version(&db, "3.1.0").unwrap();

        // 不参与同步：不在同步键里、不改设置版本与变更计数，导出 / 同步的 AppSettings 与导出文件里都没有它
        assert!(!settings_kv::is_synced_setting(LAST_RUN_VERSION_KEY));
        assert_eq!(version(&db), block_version);
        assert_eq!(crate::todo::change_seq(&db).unwrap(), seq);
        let settings = db
            .with_connection(|conn| Ok(crate::data::read_app_settings(conn)))
            .unwrap();
        let json = serde_json::to_string(&settings).unwrap();
        assert!(
            !json.contains("lastRun") && !json.contains("last_run"),
            "{json}"
        );
        let export = crate::data::export_json(&db).unwrap();
        assert!(
            !export.contains("lastRun") && !export.contains("last_run"),
            "{export}"
        );
    }

    #[test]
    fn screen_configs_upsert_keep_display_name_and_list_newest_first() {
        let db = Database::new_in_memory().unwrap();
        let mut req = SaveScreenConfigRequest {
            config_id: "1_1920x1080@100".to_string(),
            display_name: Some("1屏: 1920x1080 (100%)".to_string()),
            window_x: 10,
            window_y: 20,
            window_width: 380,
            window_height: 600,
            is_fixed: false,
        };
        save_screen_config(&db, &req).unwrap();
        req.display_name = None;
        req.window_x = 30;
        req.is_fixed = true;
        let saved = save_screen_config(&db, &req).unwrap();
        assert_eq!(saved.display_name.as_deref(), Some("1屏: 1920x1080 (100%)"));
        assert_eq!((saved.window_x, saved.is_fixed), (30, true));
        let loaded = get_screen_config(&db, "1_1920x1080@100").unwrap().unwrap();
        assert_eq!((loaded.id, loaded.window_x), (saved.id, 30));
        assert!(get_screen_config(&db, "missing").unwrap().is_none());

        update_screen_config_name(&db, "1_1920x1080@100", "办公室").unwrap();
        let listed = list_screen_configs(&db).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].display_name.as_deref(), Some("办公室"));

        delete_screen_config(&db, "1_1920x1080@100").unwrap();
        assert!(list_screen_configs(&db).unwrap().is_empty());
    }

    // ---- 屏幕组合 ID（原 fence.rs）与显示名（原 appStore.ts）----

    /// 与前端 `appStore.generateScreenConfigId()` 逐字一致
    #[test]
    fn screen_config_id_matches_the_frontend_format() {
        assert_eq!(screen_config_id_of(&[]), "unknown");
        assert_eq!(screen_config_id_of(&[(1920, 1080, 1.0)]), "1_1920x1080@100");
        // 双屏：按面积降序，与枚举顺序无关
        assert_eq!(
            screen_config_id_of(&[(2560, 1600, 1.25), (3840, 2160, 1.5)]),
            "2_3840x2160@150_2560x1600@125"
        );
        assert_eq!(
            screen_config_id_of(&[(3840, 2160, 1.5), (2560, 1600, 1.25)]),
            "2_3840x2160@150_2560x1600@125"
        );
        // 同面积：稳定排序，保持枚举顺序（竖屏与横屏）
        assert_eq!(
            screen_config_id_of(&[(1920, 1080, 1.0), (1080, 1920, 1.5)]),
            "2_1920x1080@100_1080x1920@150"
        );
        assert_eq!(
            screen_config_id_of(&[(1080, 1920, 1.5), (1920, 1080, 1.0)]),
            "2_1080x1920@150_1920x1080@100"
        );
        // 常见缩放：1.1 * 100 = 110.00000000000001，JS Math.round 与 Rust round 都得 110
        assert_eq!(
            screen_config_id_of(&[(2560, 1440, 1.1), (1920, 1080, 1.75), (1366, 768, 1.0)]),
            "3_2560x1440@110_1920x1080@175_1366x768@100"
        );
        assert_eq!(
            screen_config_id_of(&[(3000, 2000, 2.25)]),
            "1_3000x2000@225"
        );
    }

    #[test]
    fn display_names_follow_the_frontend_format() {
        assert_eq!(screen_config_display_name("unknown"), "未知配置");
        assert_eq!(screen_config_display_name("legacy"), "旧版配置");
        assert_eq!(
            screen_config_display_name("2_3840x2160@150_1920x1080@100"),
            "2屏: 3840x2160 (150%) + 1920x1080 (100%)"
        );
        assert_eq!(
            screen_config_display_name("1_1920x1080"),
            "1屏: 1920x1080 (undefined%)"
        );
        // 新多屏格式：按物理顺序展示，标出方向与主屏
        assert_eq!(
            screen_config_display_name("2_2560x1440@100@-1,0_2560x1600@125@0,0p"),
            "2屏 (左→右): 2560x1440 (100%) + 2560x1600 (125%, 主)"
        );
        assert_eq!(
            screen_config_display_name("2_2560x1600@125@0,0p_2560x1440@100@1,0"),
            "2屏 (左→右): 2560x1600 (125%, 主) + 2560x1440 (100%)"
        );
        assert_eq!(
            screen_config_display_name("2_2560x1440@100@0,-1_2560x1600@125@0,0p"),
            "2屏 (上→下): 2560x1440 (100%) + 2560x1600 (125%, 主)"
        );
        assert_eq!(
            screen_config_display_name("3_1920x1080@100@0,-1_1920x1080@100@0,0p_1920x1080@100@1,0"),
            "3屏: 1920x1080 (100%, 上) + 1920x1080 (100%, 主) + 1920x1080 (100%, 右)"
        );
    }

    #[test]
    fn screen_config_info_handles_legacy_and_spatial_formats() {
        assert_eq!(
            format_screen_config_info("1_1920x1080@100"),
            "1 个显示器: 1920x1080 100%"
        );
        assert_eq!(
            format_screen_config_info("2_2560x1440@125_1920x1080@100"),
            "2 个显示器: 2560x1440 125%, 1920x1080 100%"
        );
        assert_eq!(
            format_screen_config_info("2_2560x1440@100@-1,0_2560x1600@125@0,0p"),
            "2 个显示器 (左→右): 2560x1440 100%, 2560x1600 125% (主)"
        );
        assert_eq!(
            format_screen_config_info("2_2560x1600@125@0,0p_2560x1440@100@1,0"),
            "2 个显示器 (左→右): 2560x1600 125% (主), 2560x1440 100%"
        );
        assert_eq!(
            format_screen_config_info("2_2560x1440@100@0,-1_2560x1600@125@0,0p"),
            "2 个显示器 (上→下): 2560x1440 100%, 2560x1600 125% (主)"
        );
        assert_eq!(
            format_screen_config_info("3_1920x1080@100@0,-1_1920x1080@100@0,0p_1920x1080@100@1,0"),
            "3 个显示器: 1920x1080 100% (上), 1920x1080 100% (主), 1920x1080 100% (右)"
        );
        assert_eq!(format_screen_config_info("legacy"), "旧版本迁移的配置");
        assert_eq!(format_screen_config_info("unknown"), "未知屏幕配置");
        assert_eq!(format_screen_config_info("odd"), "odd");
    }

    #[test]
    fn spatial_screen_config_id_distinguishes_arrangement_and_primary() {
        // 空与单屏：与旧格式完全一致
        assert_eq!(screen_config_id_for_monitors(&[]), "unknown");
        assert_eq!(
            screen_config_id_for_monitors(&[ScreenMonitor::new(0, 0, 2560, 1600, 1.25, true)]),
            "1_2560x1600@125"
        );

        // 家里：外接屏在左，笔记本主屏在右
        let home = screen_config_id_for_monitors(&[
            ScreenMonitor::new(0, 0, 2560, 1600, 1.25, true),
            ScreenMonitor::new(-2560, 0, 2560, 1440, 1.0, false),
        ]);
        assert_eq!(home, "2_2560x1440@100@-1,0_2560x1600@125@0,0p");

        // 公司：笔记本主屏在左，外接屏在右
        let office = screen_config_id_for_monitors(&[
            ScreenMonitor::new(0, 0, 2560, 1600, 1.25, true),
            ScreenMonitor::new(2560, 0, 2560, 1440, 1.0, false),
        ]);
        assert_eq!(office, "2_2560x1600@125@0,0p_2560x1440@100@1,0");
        assert_ne!(home, office);

        // 枚举顺序相反不影响结果
        let home_rev = screen_config_id_for_monitors(&[
            ScreenMonitor::new(-2560, 0, 2560, 1440, 1.0, false),
            ScreenMonitor::new(0, 0, 2560, 1600, 1.25, true),
        ]);
        assert_eq!(home, home_rev);

        // 系统显示设置里上下微调对齐高度（顶对齐 / 居中 / 底对齐 / 略高）仍命中同一个组合
        for y_offset in [-120, 0, 80, 160] {
            let nudged = screen_config_id_for_monitors(&[
                ScreenMonitor::new(0, 0, 2560, 1600, 1.25, true),
                ScreenMonitor::new(-2560, y_offset, 2560, 1440, 1.0, false),
            ]);
            assert_eq!(nudged, home, "y_offset={y_offset}");
        }

        // 左右物理顺序相同，但切换了主屏 → 虚拟坐标整体平移，必须区分
        let home_ext_primary = screen_config_id_for_monitors(&[
            ScreenMonitor::new(0, 0, 2560, 1440, 1.0, true),
            ScreenMonitor::new(2560, 0, 2560, 1600, 1.25, false),
        ]);
        assert_eq!(home_ext_primary, "2_2560x1440@100@0,0p_2560x1600@125@1,0");
        assert_ne!(home_ext_primary, home);
        assert_ne!(home_ext_primary, office);

        // 上下堆叠 ≠ 左右并排
        let stacked_above = screen_config_id_for_monitors(&[
            ScreenMonitor::new(0, -1440, 2560, 1440, 1.0, false),
            ScreenMonitor::new(0, 0, 2560, 1600, 1.25, true),
        ]);
        assert_eq!(stacked_above, "2_2560x1440@100@0,-1_2560x1600@125@0,0p");
        assert_ne!(stacked_above, home);

        // 两块完全相同规格的屏，主屏在左 vs 主屏在右
        let twin_left_primary = screen_config_id_for_monitors(&[
            ScreenMonitor::new(0, 0, 2560, 1440, 1.0, true),
            ScreenMonitor::new(2560, 0, 2560, 1440, 1.0, false),
        ]);
        let twin_right_primary = screen_config_id_for_monitors(&[
            ScreenMonitor::new(-2560, 0, 2560, 1440, 1.0, false),
            ScreenMonitor::new(0, 0, 2560, 1440, 1.0, true),
        ]);
        assert_ne!(twin_left_primary, twin_right_primary);

        // 倒 T 形（上方宽屏跨过下方左右两屏）：下排两屏不能因为上屏跨列而撞槽位
        let inv_t = screen_config_id_for_monitors(&[
            ScreenMonitor::new(-960, -1440, 3840, 1440, 1.0, false),
            ScreenMonitor::new(-960, 0, 1920, 1080, 1.0, false),
            ScreenMonitor::new(960, 0, 1920, 1080, 1.0, true),
        ]);
        assert_eq!(
            inv_t,
            "3_3840x1440@100@-1,-1_1920x1080@100@-1,0_1920x1080@100@0,0p"
        );

        // 三屏排成一排（都在主屏右侧）
        let three_right = screen_config_id_for_monitors(&[
            ScreenMonitor::new(0, 0, 1920, 1080, 1.0, true),
            ScreenMonitor::new(1920, 0, 1920, 1080, 1.0, false),
            ScreenMonitor::new(3840, 0, 1920, 1080, 1.0, false),
        ]);
        assert_eq!(
            three_right,
            "3_1920x1080@100@0,0p_1920x1080@100@1,0_1920x1080@100@2,0"
        );
    }

    #[test]
    fn saving_geometry_keeps_custom_screen_name_and_empty_rename_resets_default() {
        let db = Database::new_in_memory().unwrap();
        let id = "2_2560x1440@100@-1,0_2560x1600@125@0,0p";
        ensure_screen_config(&db, id).unwrap();
        update_screen_config_name(&db, id, "  家里  ").unwrap();

        // 窗口移动再次 save_screen_config 带默认名时，不能把用户自定义名「家里」覆盖掉
        let saved = save_screen_config(
            &db,
            &SaveScreenConfigRequest {
                config_id: id.into(),
                display_name: Some(screen_config_display_name(id)),
                window_x: -2000,
                window_y: 120,
                window_width: 380,
                window_height: 600,
                is_fixed: true,
            },
        )
        .unwrap();
        assert_eq!(saved.display_name.as_deref(), Some("家里"));
        assert_eq!((saved.window_x, saved.is_fixed), (-2000, true));

        // 传入空白名称恢复默认名
        update_screen_config_name(&db, id, "   ").unwrap();
        let reset = get_screen_config(&db, id).unwrap().unwrap();
        assert_eq!(
            reset.display_name.as_deref(),
            Some(screen_config_display_name(id).as_str())
        );

        // 超长名称拒绝
        let too_long = "名".repeat(MAX_SCREEN_CONFIG_NAME_CHARS + 1);
        assert!(update_screen_config_name(&db, id, &too_long).is_err());
    }

    #[test]
    fn adopt_legacy_screen_config_only_claims_when_layouts_fit_current_monitors() {
        let db = Database::new_in_memory().unwrap();
        let legacy = "2_2560x1600@125_2560x1440@100";
        let home = "2_2560x1440@100@-1,0_2560x1600@125@0,0p";
        let office = "2_2560x1600@125@0,0p_2560x1440@100@1,0";
        let home_rects = [(-2560, 0, 2560, 1440), (0, 0, 2560, 1600)];
        let office_rects = [(0, 0, 2560, 1600), (2560, 0, 2560, 1440)];

        // 旧版保存在家里的布局：清单窗口在左屏 (-2000, 100)，收纳箱也在左屏 (-500, 80)
        db.with_connection(|conn| {
            conn.execute_batch(
                "INSERT INTO screen_configs (config_id, display_name, window_x, window_y, window_width, window_height, is_fixed, updated_at)
                     VALUES ('2_2560x1600@125_2560x1440@100', '2屏: 2560x1600 (125%) + 2560x1440 (100%)', -2000, 100, 380, 600, 1, '2026-10-15 09:00:00');
                 INSERT OR IGNORE INTO window_prefs (window_key, updated_at) VALUES ('list:1', '2026-10-15 09:00:00');
                 INSERT INTO window_layouts (window_key, screen_config_id, x, y, width, height, is_fixed, updated_at)
                     VALUES ('list:1', '2_2560x1600@125_2560x1440@100', -2000, 100, 380, 600, 1, '2026-10-15 09:00:00');
                 INSERT INTO fences (id, title, folder_name, x, y, width, height, created_at, updated_at)
                     VALUES (1, '收纳箱', '收纳箱', -500, 80, 368, 334, '', '');
                 INSERT INTO fence_layouts (fence_id, screen_config_id, x, y, width, height, updated_at)
                     VALUES (1, '2_2560x1600@125_2560x1440@100', -500, 80, 368, 334, '');",
            )
        })
        .unwrap();

        // 先在公司启动新版：旧布局坐标在 [-2560, 0)，落在公司显示器外 → 不误认领
        assert!(!adopt_legacy_screen_config(&db, legacy, office, &office_rects).unwrap());
        assert!(get_screen_config(&db, legacy).unwrap().is_some());
        assert!(get_screen_config(&db, office).unwrap().is_none());

        // 回到家里启动 / 切屏：旧布局全部落在家里显示器内 → 原子迁移，且旧自动默认名升级为新默认名
        assert!(adopt_legacy_screen_config(&db, legacy, home, &home_rects).unwrap());
        assert!(get_screen_config(&db, legacy).unwrap().is_none());
        let migrated = get_screen_config(&db, home).unwrap().unwrap();
        assert_eq!(
            migrated.display_name.as_deref(),
            Some("2屏 (左→右): 2560x1440 (100%) + 2560x1600 (125%, 主)")
        );
        let wl = crate::window_prefs::layouts_for_screen(&db, home).unwrap();
        assert_eq!(wl.len(), 1);
        assert_eq!((wl[0].x, wl[0].y, wl[0].is_fixed), (-2000, 100, true));
        let fence_count: i64 = db
            .with_connection(|conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM fence_layouts WHERE screen_config_id = ?1",
                    [home],
                    |r| r.get(0),
                )
            })
            .unwrap();
        assert_eq!(fence_count, 1);

        // 幂等：再次调用返回 false
        assert!(!adopt_legacy_screen_config(&db, legacy, home, &home_rects).unwrap());
    }
}
