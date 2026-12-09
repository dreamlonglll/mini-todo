//! 应用内通知窗口（设置 → 常规「通知方式 = 软件通知」）。
//!
//! 窗口客户区 360×132（逻辑，透明、`WindowKind::PopUp` 置顶、不进任务栏、不抢焦点、不可缩放），
//! 卡片贴合窗口客户区并匹配系统圆角（8px），直接呈现系统原生硬件外阴影；位置由 core 的
//! `reminder::notification_position` 计算（主显示器工作区右下角起自下而上叠放、满列向左换列），
//! 槽位 `NOTIFICATION_SLOTS` 在窗口关闭时归还。
//!
//! 外观与交互：
//! - 配色自动跟随默认清单窗口的浅 / 深色主题（订阅 `AppState`，切换主题时实时更新）
//! - 左侧待办强调色条 + 柔底铃铛徽章，右侧展示提醒时间 / 重复标识、单行省略标题与清洗后的 2 行纯文本描述
//! - 进场带 240ms 柔和淡入与内容右侧微滑入动效
//! - 点击卡片主体打开该待办只读详情并关闭通知（无 `todo_id` 时直接关闭）；底部提供「完成」与「知道了」快捷操作，
//!   右上角提供关闭按钮

use chrono::{Datelike as _, Duration as ChronoDuration, Local, NaiveDate};
use gpui_kit::{
    Animation, AnimationExt as _, AnyWindowHandle, App, AppContext as _, Bounds, ClickEvent,
    Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    WindowKind as GpuiWindowKind, div, point, prelude::FluentBuilder as _, px, relative,
};
use mini_todo_core::db::Todo;
use mini_todo_core::reminder::{
    self, DEFAULT_BODY, FALLBACK_WORK_AREA, NOTIFICATION_SLOTS, NotificationSize, REQUESTED_SIZE,
    Reminder, WorkArea,
};

use super::block::{BlockKey, DEFAULT_LIST_ID};
use super::{ChildOf, WindowKind, WindowManager, WindowSpec, editor, logical_size};
use crate::assets::EpIcon;
use crate::platform;
use crate::services::notice;
use crate::state::AppState;
use crate::theme::{self, light, notification_tokens, notification_window as dims};
use crate::ui::icon::icon;
use crate::ui::message::{self, MessageKind};
use crate::util::datetime::{self, DateTimeKind};

/// 通知内容
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationContent {
    pub todo_id: Option<i64>,
    /// 标题（空时界面显示 `待办提醒`）
    pub title: String,
    /// 描述原文（展示时清洗为纯文本预览；空时显示轻引导文案）
    pub description: String,
    /// 待办颜色（HEX，如 `#EF4444`；空或非法时回落主色）
    pub color: Option<String>,
    /// 提醒时间（规范存储格式或兼容 K1 格式；用于顶部元信息展示）
    pub notify_at: Option<String>,
    /// 提前提醒分钟数（>0 时在时间后补充提前量）
    pub notify_before: i32,
    /// 是否重复提醒（展示重复小图标）
    pub repeat_enabled: bool,
    /// 所属清单 id（`None` 时按默认清单处理）
    pub list_id: Option<i64>,
}

impl From<&Reminder> for NotificationContent {
    fn from(reminder: &Reminder) -> Self {
        Self {
            todo_id: Some(reminder.id),
            title: reminder.title.clone(),
            description: reminder.description.clone().unwrap_or_default(),
            color: (!reminder.color.trim().is_empty()).then(|| reminder.color.clone()),
            notify_at: reminder.notify_at.clone(),
            notify_before: reminder.notify_before,
            repeat_enabled: reminder.repeat_enabled,
            list_id: reminder.list_id,
        }
    }
}

impl From<&Todo> for NotificationContent {
    fn from(todo: &Todo) -> Self {
        Self {
            todo_id: Some(todo.id),
            title: todo.title.clone(),
            description: todo.description.clone().unwrap_or_default(),
            color: (!todo.color.trim().is_empty()).then(|| todo.color.clone()),
            notify_at: todo.notify_at.clone(),
            notify_before: todo.notify_before,
            repeat_enabled: todo.repeat_enabled,
            list_id: todo.list_id,
        }
    }
}

/// 通知弹窗专用字号缩放：尊重全局字号设置，但限制在 `[0.85, 1.15]` 内，避免大字号撑爆固定尺寸的浮窗卡片
fn notif_px(cx: &App, base: f32) -> Pixels {
    let scale = theme::font_scale(cx).clamp(0.85, 1.15);
    px((base * scale).round())
}

/// Cubic ease-out 缓动（快进缓停，贴合系统通知滑入的物理手感）
fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

/// 顶部提醒时间元信息（`notify_at` 不可解析或缺失时返回 `待办提醒`）
fn format_reminder_meta(notify_at: Option<&str>, notify_before: i32, today: NaiveDate) -> String {
    let Some(dt) = datetime::parse_date_time(notify_at, DateTimeKind::Notify) else {
        return "待办提醒".to_string();
    };
    let date = dt.date();
    let time_part = dt.format("%H:%M");
    let mut text = if date == today {
        format!("今天 {time_part}")
    } else if date == today + ChronoDuration::days(1) {
        format!("明天 {time_part}")
    } else if date == today - ChronoDuration::days(1) {
        format!("昨天 {time_part}")
    } else if date.year() == today.year() {
        format!("{} {time_part}", dt.format("%m-%d"))
    } else {
        format!("{} {time_part}", dt.format("%Y-%m-%d"))
    };
    if notify_before > 0 {
        if notify_before % 60 == 0 {
            text.push_str(&format!(" · 提前 {} 小时", notify_before / 60));
        } else {
            text.push_str(&format!(" · 提前 {notify_before} 分钟"));
        }
    }
    text
}

/// 把 Markdown 描述清洗为适合 2 行通知预览的纯文本摘要：
/// 去掉标题井号、列表符号、表格边框、代码块围栏、`<br />` 占位、行内粗体/斜体/删除线/代码标记；
/// 图片 `![alt](url)` 替换为 `[图片]`，链接 `[text](url)` 保留 `text`；连续空白折成单个空格。
fn markdown_to_plain_preview(raw: &str) -> String {
    let mut chunks: Vec<String> = Vec::new();
    for raw_line in raw.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || is_br_placeholder(line)
            || line.starts_with("```")
            || line.starts_with("~~~")
            || is_table_separator(line)
        {
            continue;
        }
        let cleaned_line = strip_block_prefix(line);
        let cleaned_inline = clean_inline_markdown(&cleaned_line);
        for word in cleaned_inline.split_whitespace() {
            chunks.push(word.to_string());
        }
    }
    chunks.join(" ")
}

/// 独占一行的 `<br>` / `<br/>` / `<br />`（编辑器空段落占位）
fn is_br_placeholder(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    matches!(lower.as_str(), "<br>" | "<br/>" | "<br />")
}

/// GFM 表格分隔行（例如 `| --- | :---: | ---: |`）
fn is_table_separator(line: &str) -> bool {
    let has_dash = line.contains('-');
    has_dash
        && line
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

/// 去掉块级前缀：引用 `>`、标题 `#`、任务项 `- [x]`、无序列表 `-`/`*`/`+`、有序列表 `1.`/`1)`、表格 `|`
fn strip_block_prefix(line: &str) -> String {
    let mut s = line.trim();
    loop {
        if let Some(rest) = s.strip_prefix('>') {
            s = rest.trim_start();
            continue;
        }
        break;
    }
    // 标题 `# ` .. `###### `
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &s[hashes..];
        if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
            s = rest.trim_start();
        }
    }
    // 无序列表 / 任务清单
    if let Some(rest) = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("+ "))
    {
        s = rest.trim_start();
        if let Some(task_rest) = s
            .strip_prefix("[x] ")
            .or_else(|| s.strip_prefix("[X] "))
            .or_else(|| s.strip_prefix("[ ] "))
        {
            s = task_rest.trim_start();
        }
    } else {
        // 有序列表 `1. ` / `12) `
        let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 {
            let after_digits = &s[digits..];
            if let Some(rest) = after_digits
                .strip_prefix(". ")
                .or_else(|| after_digits.strip_prefix(") "))
            {
                s = rest.trim_start();
            }
        }
    }
    // 表格单元格分隔符
    if s.contains('|') {
        s.replace('|', " ")
    } else {
        s.to_string()
    }
}

/// 清洗行内 Markdown：图片 `![alt](url)` → `[图片]`、链接 `[label](url)` → `label`、
/// 去掉反斜杠转义与 `**`/`__`/`~~`/`` ` ``/`*` 标记
fn clean_inline_markdown(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        // 反斜杠转义常见 Markdown 标点
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if matches!(
                next,
                b'\\' | b'`' | b'*' | b'_' | b'[' | b']' | b'(' | b')' | b'#' | b'~' | b'!' | b'>'
            ) {
                out.push(next as char);
                i += 2;
                continue;
            }
        }
        // 图片 `![alt](url)`
        if bytes[i] == b'!'
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'['
            && let Some((_alt, end)) = parse_bracket_link(input, i + 1)
        {
            out.push_str("[图片]");
            i = end;
            continue;
        }
        // 链接 `[label](url)`
        if bytes[i] == b'['
            && let Some((label, end)) = parse_bracket_link(input, i)
        {
            out.push_str(&clean_inline_markdown(label));
            i = end;
            continue;
        }
        // 双字符格式符 `**` / `__` / `~~`
        if i + 1 < bytes.len() {
            let pair = &bytes[i..i + 2];
            if pair == b"**" || pair == b"__" || pair == b"~~" {
                i += 2;
                continue;
            }
        }
        // 单字符行内代码 / 斜体标记 `` ` `` / `*`
        if bytes[i] == b'`' || bytes[i] == b'*' {
            i += 1;
            continue;
        }
        // 普通 UTF-8 字符
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 从 `[` 开始解析 `[text](target)`，支持 target 内一层平衡括号；成功返回 `(text, 结束字节下标)`
fn parse_bracket_link(s: &str, open_bracket: usize) -> Option<(&str, usize)> {
    let bytes = s.as_bytes();
    if bytes.get(open_bracket) != Some(&b'[') {
        return None;
    }
    let mut i = open_bracket + 1;
    let mut bracket_depth = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'[' => bracket_depth += 1,
            b']' => {
                bracket_depth -= 1;
                if bracket_depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    if bracket_depth != 0 || bytes.get(i + 1) != Some(&b'(') {
        return None;
    }
    let text = &s[open_bracket + 1..i];
    let mut j = i + 2;
    let mut paren_depth = 1usize;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => {
                j += 2;
                continue;
            }
            b'(' => paren_depth += 1,
            b')' => {
                paren_depth -= 1;
                if paren_depth == 0 {
                    return Some((text, j + 1));
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// 通知窗口视图
///
/// ```text
/// div.notification-window    360×132 满窗圆角 8（贴合系统圆角与原生外阴影）、不透明主题底、1px 细边、240ms 淡入
/// ├─ body (flex:1)           点击打开待办详情（无 todo_id 时关闭），进场伴随 10px 右侧微滑入
/// │  ├─ accent-bar           3.5px 内嵌圆角强调色条（待办颜色）
/// │  ├─ icon-box             34×34 柔色底 + 1px 淡边 + 17px 铃铛图标
/// │  └─ text-col             元信息（提醒时间 + 重复图标）+ 右上角关闭按钮 / 单行标题 / 2 行省略纯文本描述
/// └─ footer (h 34px)         左侧清单名或 Mini Todo，右侧「完成」+「知道了」快捷按钮
/// ```
pub struct NotificationWindow {
    pub label: String,
    pub content: NotificationContent,
    preview_description: String,
    state: Entity<AppState>,
    area: WorkArea,
    slot: u32,
    placed_for: NotificationSize,
    _subscriptions: Vec<Subscription>,
}

impl NotificationWindow {
    fn new(
        label: String,
        content: NotificationContent,
        area: WorkArea,
        slot: u32,
        placed_for: NotificationSize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = AppState::global(cx);
        let preview_description = markdown_to_plain_preview(&content.description);
        let subscriptions = vec![
            cx.observe_window_bounds(window, |this, window, cx| this.fit(window, cx)),
            cx.observe(&state, |_, _, cx| cx.notify()),
        ];
        Self {
            label,
            content,
            preview_description,
            state,
            area,
            slot,
            placed_for,
            _subscriptions: subscriptions,
        }
    }

    /// 记下真实尺寸；与摆放时假设的不同就按真实尺寸重算本槽位并移过去。
    /// 尺寸与位置都按**客户区**（GPUI `window.bounds()` 就是客户区；外框另有不可见边框）
    fn fit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = window.bounds();
        let actual = NotificationSize {
            width: f64::from(f32::from(bounds.size.width)),
            height: f64::from(f32::from(bounds.size.height)),
        };
        if actual.width <= 0. || actual.height <= 0. {
            return;
        }
        if let Some((x, y)) =
            reminder::fit_to_actual_size(self.area, self.slot, self.placed_for, actual)
        {
            self.placed_for = actual;
            // 逻辑 → 本 crate 的物理像素口径（Windows / Linux = scale_factor；macOS 是统一系数，见 platform 模块文档）
            let scale = platform::physical_scale(window);
            platform::set_client_position_physical(
                window,
                cx,
                (x * scale).round() as i32,
                (y * scale).round() as i32,
            );
        }
    }

    /// 点击卡片主体：有 `todo_id` 时关闭通知并打开只读详情，否则直接关闭
    fn on_body_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let todo_id = self.content.todo_id;
        window.remove_window();
        if let Some(id) = todo_id {
            cx.defer(move |cx| open_todo_detail(cx, id));
        }
    }

    /// 点击「完成」按钮：立即关闭通知，并在应用级任务里显式将该待办标记为已完成
    fn on_complete_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(id) = self.content.todo_id else {
            window.remove_window();
            return;
        };
        window.remove_window();
        cx.defer(move |cx| complete_todo_from_notification(cx, id));
    }
}

/// 关闭通知后在应用级打开该待办的只读详情（macOS 先激活应用；默认清单窗口无模态子窗时复用其显示器与自动刷新语义）
fn open_todo_detail(cx: &mut App, todo_id: i64) {
    #[cfg(target_os = "macos")]
    cx.activate(true);

    let exists = AppState::global(cx).read(cx).todo(todo_id).is_some();
    if !exists {
        log::info!("[notification] 待办 #{todo_id} 已不存在，跳过打开详情");
        return;
    }

    let parent = WindowManager::default_list(cx)
        .filter(|main| !WindowManager::has_modal_child(cx, main.window_id()))
        .map(|main| ChildOf::handle(main, cx).unowned());

    if let Some(handle) = editor::open(cx, parent, Some(todo_id), editor::EditorMode::View) {
        let _ = cx.update_window(handle, |_, window, cx| platform::bring_to_front(window, cx));
    }
}

/// 关闭通知后在应用级将待办标记为已完成（任务不绑定通知窗口生命周期，失败时经 `services::notice` 提示）
fn complete_todo_from_notification(cx: &mut App, todo_id: i64) {
    let state = AppState::global(cx);
    if state.read(cx).todo(todo_id).is_none() {
        log::info!("[notification] 待办 #{todo_id} 已不存在，跳过标记完成");
        return;
    }
    let task = state.update(cx, |state, cx| state.set_completed(todo_id, true, cx));
    cx.spawn(async move |cx| {
        if let Err(e) = task.await {
            log::error!("[notification] 标记待办 #{todo_id} 完成失败: {e}");
            cx.update(|cx| {
                notice::show(
                    cx,
                    MessageKind::Error,
                    message::error_text("标记完成失败", &e),
                );
            });
        }
    })
    .detach();
}

impl Render for NotificationWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let dark = state.is_dark(BlockKey::DEFAULT_LIST);
        let tokens = notification_tokens(dark);

        let live_todo = self.content.todo_id.and_then(|id| state.todo(id));
        let is_completed = live_todo.is_some_and(|t| t.completed);

        // 强调色优先用通知自带待办色，其次取最新待办色，最后回落品牌主色
        let accent_str = self
            .content
            .color
            .as_deref()
            .filter(|c| !c.trim().is_empty())
            .or_else(|| live_todo.map(|t| t.color.as_str()))
            .unwrap_or_default();
        let accent = theme::todo_color(accent_str, light().primary);
        let (icon_bg, icon_border) = tokens.icon_surface(accent);

        let title = if self.content.title.trim().is_empty() {
            SharedString::from("待办提醒")
        } else {
            SharedString::from(self.content.title.clone())
        };
        let meta_text = SharedString::from(format_reminder_meta(
            self.content.notify_at.as_deref(),
            self.content.notify_before,
            Local::now().date_naive(),
        ));

        let has_preview = !self.preview_description.is_empty();
        let body_text = if has_preview {
            SharedString::from(self.preview_description.clone())
        } else if self.content.todo_id.is_some() {
            SharedString::from("点击查看待办详情")
        } else {
            SharedString::from(DEFAULT_BODY)
        };

        // 多清单时展示所属清单名，单清单或通用通知展示 Mini Todo
        let show_list_name = state.lists.len() > 1 && self.content.todo_id.is_some();
        let footer_label = if show_list_name {
            let list_id = self
                .content
                .list_id
                .or_else(|| live_todo.and_then(|t| t.list_id))
                .unwrap_or(DEFAULT_LIST_ID);
            let name = state.list_name(list_id);
            if name.is_empty() {
                SharedString::from("Mini Todo")
            } else {
                SharedString::from(name)
            }
        } else {
            SharedString::from("Mini Todo")
        };

        let close_btn = div()
            .id("notification-close")
            .group("notification-close")
            .flex_none()
            .size(px(dims::CLOSE_BTN_SIZE))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .hover(move |s| s.bg(tokens.close_hover_bg))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|_, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                window.remove_window();
            }))
            .child(
                icon(EpIcon::Close, dims::CLOSE_ICON_SIZE, tokens.close_icon)
                    .group_hover("notification-close", move |s| {
                        s.text_color(tokens.close_hover_icon)
                    }),
            );

        let meta_row = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .mb(px(2.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .overflow_hidden()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(notif_px(cx, 11.))
                            .line_height(relative(1.2))
                            .text_color(tokens.meta)
                            .child(meta_text),
                    )
                    .when(self.content.repeat_enabled, |this| {
                        this.child(div().flex_none().flex().items_center().child(icon(
                            EpIcon::RefreshRight,
                            11.,
                            tokens.repeat_icon,
                        )))
                    }),
            )
            .child(close_btn);

        let body = div()
            .id("notification-body")
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .gap(px(10.))
            .pt(px(10.))
            .pb(px(6.))
            .pl(px(11.))
            .pr(px(10.))
            .cursor_pointer()
            .on_click(cx.listener(Self::on_body_click))
            // 左侧强调色条（内嵌圆角胶囊，上下略收与内容视觉重心齐平）
            .child(
                div().flex_none().flex().flex_col().py(px(3.)).child(
                    div()
                        .w(px(dims::ACCENT_BAR_WIDTH))
                        .flex_1()
                        .rounded_full()
                        .bg(accent),
                ),
            )
            // 柔色底铃铛徽章
            .child(
                div()
                    .flex_none()
                    .mt(px(2.))
                    .size(px(dims::ICON_BOX_SIZE))
                    .rounded(px(dims::ICON_BOX_RADIUS))
                    .bg(icon_bg)
                    .border_1()
                    .border_color(icon_border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(EpIcon::Bell, dims::ICON_SIZE, accent)),
            )
            // 右侧正文列
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(meta_row)
                    .child(
                        div()
                            .flex_none()
                            .mb(px(2.))
                            .text_size(notif_px(cx, 14.))
                            .line_height(relative(1.35))
                            .font_weight(theme::WEIGHT_SEMIBOLD)
                            .text_color(tokens.title)
                            .truncate()
                            .child(title),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_size(notif_px(cx, 12.))
                            .line_height(relative(1.42))
                            .text_color(if has_preview {
                                tokens.description
                            } else {
                                tokens.placeholder
                            })
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(body_text),
                    ),
            )
            .with_animation(
                SharedString::from(format!("notif-body-{}", self.label)),
                Animation::new(dims::ENTER_DURATION).with_easing(ease_out_cubic),
                |el, delta| el.left(px(dims::ENTER_SLIDE_X * (1.0 - delta))),
            );

        let complete_action = self.content.todo_id.map(|_| {
            if is_completed {
                div()
                    .flex_none()
                    .h(px(dims::ACTION_BTN_HEIGHT))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(notif_px(cx, 11.5))
                    .text_color(tokens.done_text)
                    .child(icon(EpIcon::SuccessFilled, 12., tokens.done_text))
                    .child("已完成")
                    .into_any_element()
            } else {
                div()
                    .id("notification-complete")
                    .group("notification-complete")
                    .flex_none()
                    .h(px(dims::ACTION_BTN_HEIGHT))
                    .px(px(9.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .rounded(px(dims::ACTION_BTN_RADIUS))
                    .bg(tokens.complete_bg)
                    .border_1()
                    .border_color(tokens.complete_border)
                    .text_size(notif_px(cx, 11.5))
                    .line_height(relative(1.))
                    .text_color(tokens.complete_text)
                    .cursor_pointer()
                    .hover(move |s| {
                        s.bg(tokens.complete_hover_bg)
                            .border_color(tokens.complete_hover_border)
                            .text_color(tokens.complete_hover_text)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(Self::on_complete_click))
                    .child(
                        icon(EpIcon::Select, 11., tokens.complete_icon)
                            .group_hover("notification-complete", move |s| {
                                s.text_color(tokens.complete_hover_text)
                            }),
                    )
                    .child("完成")
                    .into_any_element()
            }
        });

        let dismiss_btn = div()
            .id("notification-dismiss")
            .flex_none()
            .h(px(dims::ACTION_BTN_HEIGHT))
            .px(px(9.))
            .flex()
            .items_center()
            .rounded(px(dims::ACTION_BTN_RADIUS))
            .bg(tokens.btn_bg)
            .border_1()
            .border_color(tokens.btn_border)
            .text_size(notif_px(cx, 11.5))
            .line_height(relative(1.))
            .text_color(tokens.btn_text)
            .cursor_pointer()
            .hover(move |s| {
                s.bg(tokens.btn_hover_bg)
                    .border_color(tokens.btn_hover_border)
                    .text_color(tokens.btn_hover_text)
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|_, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                window.remove_window();
            }))
            .child("知道了");

        let footer = div()
            .flex_none()
            .h(px(dims::FOOTER_HEIGHT))
            .px(px(12.))
            .bg(tokens.footer_bg)
            .border_t_1()
            .border_color(tokens.footer_border)
            .rounded_bl(px(dims::FOOTER_RADIUS))
            .rounded_br(px(dims::FOOTER_RADIUS))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .overflow_hidden()
                    .child(if show_list_name {
                        icon(EpIcon::List, 11., tokens.footer_text).into_any_element()
                    } else {
                        div()
                            .flex_none()
                            .size(px(5.))
                            .rounded_full()
                            .bg(accent)
                            .into_any_element()
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(notif_px(cx, 11.))
                            .line_height(relative(1.2))
                            .text_color(tokens.footer_text)
                            .child(footer_label),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .children(complete_action)
                    .child(dismiss_btn),
            );

        div()
            .id("notification-window")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .font(theme::ui_font(cx))
            .text_size(notif_px(cx, 14.))
            .line_height(relative(theme::LINE_HEIGHT))
            .bg(tokens.card_bg)
            .rounded(px(dims::CARD_RADIUS))
            .border_1()
            .border_color(tokens.card_border)
            .hover(move |s| s.border_color(tokens.card_border_hover))
            .child(body)
            .child(footer)
            .with_animation(
                SharedString::from(format!("notif-enter-{}", self.label)),
                Animation::new(dims::ENTER_DURATION).with_easing(ease_out_cubic),
                |el, delta| el.opacity(delta),
            )
    }
}

/// 主显示器工作区（逻辑像素）
fn primary_work_area(cx: &App) -> WorkArea {
    platform::primary_monitor(cx)
        .map(|m| {
            let work = m.logical_work();
            WorkArea {
                x: f64::from(f32::from(work.origin.x)),
                y: f64::from(f32::from(work.origin.y)),
                width: f64::from(f32::from(work.size.width)),
                height: f64::from(f32::from(work.size.height)),
            }
        })
        .unwrap_or(FALLBACK_WORK_AREA)
}

/// 打开一个通知窗口；失败时归还槽位并返回 `None`
pub fn open(cx: &mut App, content: NotificationContent) -> Option<AnyWindowHandle> {
    let label = reminder::next_window_label();
    let slot = NOTIFICATION_SLOTS.acquire();
    let area = primary_work_area(cx);
    let size = reminder::last_actual_size().unwrap_or(REQUESTED_SIZE);
    let (x, y) = reminder::notification_position(area, size, slot);
    let mut spec = WindowSpec::new(
        "通知",
        Bounds::new(
            point(px(x as f32), px(y as f32)),
            logical_size(size.width as f32, size.height as f32),
        ),
    );
    spec.transparent = true;
    spec.resizable = false;
    spec.minimizable = false;
    spec.focus = false;
    spec.kind = GpuiWindowKind::PopUp;
    spec.display_id = platform::primary_monitor(cx).map(|m| m.display_id);

    let view_label = label.clone();
    let handle: AnyWindowHandle = match super::open_window(cx, &spec, move |window, cx| {
        cx.new(|cx| NotificationWindow::new(view_label, content, area, slot, size, window, cx))
    }) {
        Ok(handle) => handle.into(),
        Err(e) => {
            NOTIFICATION_SLOTS.release(slot);
            log::error!("[notification] 打开通知窗口失败: {e}");
            return None;
        }
    };
    WindowManager::register(cx, WindowKind::Notification, Some(label), handle);
    WindowManager::on_closed(cx, handle, move |_| NOTIFICATION_SLOTS.release(slot));
    // 建窗返回时尺寸已经定下的平台之后不一定再发尺寸变化：立即校正一次
    let _ = cx.update_window(handle, |view, window, cx| {
        if let Ok(view) = view.downcast::<NotificationWindow>() {
            view.update(cx, |this, cx| this.fit(window, cx));
        }
    });
    Some(handle)
}

/// 关闭全部通知窗口（旧 `close_all_notification_windows`）
pub fn close_all(cx: &mut App) {
    for handle in WindowManager::all(cx, WindowKind::Notification) {
        WindowManager::close(cx, handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reminder_meta_formats_relative_dates_and_lead_time() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 15).unwrap();
        assert_eq!(
            format_reminder_meta(Some("2026-10-15 17:30:00"), 15, today),
            "今天 17:30 · 提前 15 分钟"
        );
        assert_eq!(
            format_reminder_meta(Some("2026-10-15 09:00:00"), 60, today),
            "今天 09:00 · 提前 1 小时"
        );
        assert_eq!(
            format_reminder_meta(Some("2026-10-16 20:00:00"), 0, today),
            "明天 20:00"
        );
        assert_eq!(
            format_reminder_meta(Some("2026-10-14 08:15:00"), 0, today),
            "昨天 08:15"
        );
        assert_eq!(
            format_reminder_meta(Some("2026-10-25 09:00:00"), 30, today),
            "10-25 09:00 · 提前 30 分钟"
        );
        assert_eq!(
            format_reminder_meta(Some("2027-01-05 09:00:00"), 0, today),
            "2027-01-05 09:00"
        );
        assert_eq!(format_reminder_meta(None, 15, today), "待办提醒");
        assert_eq!(format_reminder_meta(Some("invalid"), 0, today), "待办提醒");
    }

    #[test]
    fn markdown_preview_strips_syntax_and_keeps_readable_text() {
        let sample = "## 目标\n\n整理 **Q3 OKR** 的完成情况，参考 [上季度复盘](https://example.com/okr/q2)。\n\n\
                      - [x] 汇总 *完成度* 与 `sync-data.json.gz` 超过 ~~5MB~~ 8MB\n\
                      > 会议暂定 **14:00**\n\
                      ![指标截图](minitodo-image://sample.png)\n\
                      <br />\n\
                      | KR | 负责人 |\n| --- | --- |\n| 日活 | 小王 |\n\
                      ```bash\necho ok\n```";
        let plain = markdown_to_plain_preview(sample);
        assert_eq!(
            plain,
            "目标 整理 Q3 OKR 的完成情况，参考 上季度复盘。 汇总 完成度 与 sync-data.json.gz 超过 5MB 8MB 会议暂定 14:00 [图片] KR 负责人 日活 小王 echo ok"
        );
    }

    #[test]
    fn markdown_preview_handles_empty_and_escaped_text() {
        assert_eq!(markdown_to_plain_preview("   \n<br />\n  "), "");
        assert_eq!(
            markdown_to_plain_preview("1. 每次 30 分钟，用 *Shadowing* 跟读\\[测试\\]。"),
            "每次 30 分钟，用 Shadowing 跟读[测试]。"
        );
        assert_eq!(
            markdown_to_plain_preview("保留路径 C:\\Users\\demo 与 [链接](https://a.com/x(1))"),
            "保留路径 C:\\Users\\demo 与 链接"
        );
    }

    #[test]
    fn ease_out_cubic_bounds_and_monotonicity() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert!(ease_out_cubic(0.5) > 0.5);
        assert_eq!(ease_out_cubic(-1.0), 0.0);
        assert_eq!(ease_out_cubic(2.0), 1.0);
    }
}
