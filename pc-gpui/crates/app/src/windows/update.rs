//! 版本更新弹窗：点击默认清单标题栏版本号红点、设置 → 关于「检查更新」或新版本徽标时弹出，
//! 展示新版本的升级日志（优先远端 `assets/changelog.md` 聚合区间，失败回退到 GitHub Release 说明），
//! 并在 Windows 上提供「下载更新 → 校验完成 → 重启并更新（静默升级并重启）」及「前往下载」手动兜底。
//!
//! 520×600、可缩放（最小 440×440）、不透明白底；Esc 关闭（正在启动静默更新时阻止关闭）。

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px, relative,
};

use super::{ChildOf, WindowKind, WindowManager, WindowSpec, logical_size};
use crate::assets::EpIcon;
use crate::platform;
use crate::services::changelog::{self, Section};
use crate::services::update_check;
use crate::services::updater::{
    ReleaseNotes, ReleaseNotesState, UpdatePhase, Updater, format_byte_size,
};
use crate::state::{APP_VERSION, AppState};
use crate::theme::{self, changelog_window as log_dims, ep, light, update_window as dims};
use crate::ui::button::EpButton;
use crate::ui::icon::{icon, spinning};
use crate::ui::markdown::MarkdownView;
use crate::ui::scrollbar::{self, ScrollbarState};
use crate::ui::title_bar::WindowTitleBar;
use crate::util::editor_shortcuts::{self, EditorClose};

/// 窗口标题（系统标题与自绘标题栏）
pub const TITLE: &str = "版本更新";

/// 版本更新弹窗视图
pub struct UpdateWindow {
    updater: Entity<Updater>,
    state: Entity<AppState>,
    images_dir: Arc<PathBuf>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    scrollbar: ScrollbarState,
    _subscriptions: Vec<Subscription>,
}

impl UpdateWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let updater = Updater::global(cx);
        let state = AppState::global(cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let subscriptions = vec![
            cx.observe(&updater, |_, _, cx| cx.notify()),
            cx.observe(&state, |_, _, cx| cx.notify()),
        ];
        Self {
            updater,
            state,
            images_dir: Arc::new(mini_todo_core::db::paths::images_dir()),
            focus,
            scroll: ScrollHandle::new(),
            scrollbar: ScrollbarState::new(),
            _subscriptions: subscriptions,
        }
    }

    fn on_close_action(&mut self, _: &EditorClose, window: &mut Window, cx: &mut Context<Self>) {
        if *self.updater.read(cx).phase() == UpdatePhase::Installing {
            return;
        }
        crate::platform::remove_window(window, cx);
    }

    fn render_section(&self, index: usize, section: &Section, cx: &App) -> impl IntoElement {
        let palette = light();
        div()
            .flex()
            .flex_col()
            .when(index > 0, |this| {
                this.mt(px(log_dims::SECTION_GAP))
                    .pt(px(log_dims::SECTION_GAP))
                    .border_t_1()
                    .border_color(palette.border_light)
            })
            .child(
                div()
                    .mb(px(log_dims::HEADER_GAP))
                    .flex()
                    .items_baseline()
                    .gap(px(log_dims::HEADER_GAP))
                    .child(
                        div()
                            .text_size(theme::text_px(cx, log_dims::VERSION_SIZE))
                            .font_weight(theme::WEIGHT_SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(SharedString::from(section.version.clone())),
                    )
                    .when_some(section.date.clone(), |this, date| {
                        this.child(
                            div()
                                .text_size(theme::text_px(cx, log_dims::DATE_SIZE))
                                .text_color(palette.text_tertiary)
                                .child(date),
                        )
                    }),
            )
            .child(MarkdownView::new(
                SharedString::from(format!("update-changelog-{index}")),
                SharedString::from(section.display_body()),
                self.images_dir.clone(),
            ))
    }

    fn render_header(&self, cx: &App) -> impl IntoElement {
        let palette = light();
        let ep = ep();
        let updater = self.updater.read(cx);
        let release = updater.release();
        let latest = release
            .map(|r| r.display_version())
            .or_else(|| {
                self.state
                    .read(cx)
                    .latest_version
                    .as_deref()
                    .map(|v| format!("v{}", update_check::normalize_version(v)))
            })
            .unwrap_or_else(|| "新版本".into());

        let mut meta_parts: Vec<String> = Vec::new();
        if let Some(date) = release.and_then(|r| r.published_date()) {
            meta_parts.push(format!("发布于 {date}"));
        }
        if let Some(kind) = updater.install_kind()
            && let Some(asset) = updater.matched_asset()
        {
            meta_parts.push(kind.label().to_string());
            if asset.size > 0 {
                meta_parts.push(format_byte_size(asset.size));
            }
        }
        let meta_text = (!meta_parts.is_empty()).then(|| meta_parts.join(" · "));
        let badge_size = theme::scaled_size(cx, dims::BADGE_SIZE);

        div()
            .flex_none()
            .px(px(dims::HEADER_PADDING_X))
            .py(px(dims::HEADER_PADDING_Y))
            .bg(palette.bg_secondary)
            .border_b_1()
            .border_color(palette.border_light)
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(theme::text_px(cx, dims::TITLE_SIZE))
                            .font_weight(theme::WEIGHT_SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(format!("发现新版本 {latest}")),
                    )
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(2.))
                            .rounded(px(10.))
                            .bg(ep.primary_light_9)
                            .text_size(px(badge_size))
                            .line_height(px(badge_size * 1.4))
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .text_color(ep.primary)
                            .child(format!("当前 v{APP_VERSION}")),
                    ),
            )
            .when_some(meta_text, |this, meta| {
                this.child(
                    div()
                        .text_size(theme::text_px(cx, log_dims::DATE_SIZE))
                        .text_color(palette.text_tertiary)
                        .child(meta),
                )
            })
    }

    fn render_notes(&self, cx: &App) -> AnyElement {
        let palette = light();
        let updater = self.updater.read(cx);
        match updater.notes() {
            ReleaseNotesState::Idle | ReleaseNotesState::Loading => div()
                .py(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_size(theme::text_px(cx, log_dims::INTRO_SIZE))
                .text_color(palette.text_tertiary)
                .child(spinning(
                    "update-notes-spin",
                    icon(EpIcon::Loading, 16., palette.text_tertiary),
                ))
                .child("正在加载更新日志...")
                .into_any_element(),
            ReleaseNotesState::Loaded(ReleaseNotes::Sections(sections)) => {
                let items: Vec<AnyElement> = sections
                    .iter()
                    .enumerate()
                    .map(|(index, section)| {
                        self.render_section(index, section, cx).into_any_element()
                    })
                    .collect();
                div().flex().flex_col().children(items).into_any_element()
            }
            ReleaseNotesState::Loaded(ReleaseNotes::ReleaseBody(body)) => div()
                .flex()
                .flex_col()
                .child(MarkdownView::new(
                    "update-release-body",
                    SharedString::from(changelog::demote_body(body)),
                    self.images_dir.clone(),
                ))
                .into_any_element(),
            ReleaseNotesState::Loaded(ReleaseNotes::Empty) => div()
                .text_size(theme::text_px(cx, log_dims::INTRO_SIZE))
                .text_color(palette.text_tertiary)
                .child("暂无更新日志")
                .into_any_element(),
        }
    }

    fn render_status(&self, cx: &App) -> Option<AnyElement> {
        let palette = light();
        let ep = ep();
        let updater = self.updater.read(cx);
        let is_portable =
            updater.install_kind() == Some(crate::services::updater::WindowsInstallKind::Portable);

        match updater.phase() {
            UpdatePhase::Downloading { downloaded, total } => {
                let ratio = total
                    .filter(|t| *t > 0)
                    .map(|t| (*downloaded as f32 / t as f32).clamp(0.0, 1.0));
                let progress_text = match (ratio, *total) {
                    (Some(r), Some(t)) => {
                        let pct = (r * 100.0).round() as u32;
                        format!(
                            "{} / {} ({pct}%)",
                            format_byte_size(*downloaded),
                            format_byte_size(t),
                        )
                    }
                    _ => format_byte_size(*downloaded),
                };
                let fill_ratio = ratio.unwrap_or(0.35);
                Some(
                    div()
                        .flex_none()
                        .px(px(dims::STATUS_PADDING_X))
                        .py(px(dims::STATUS_PADDING_Y))
                        .bg(palette.bg_secondary)
                        .border_t_1()
                        .border_color(palette.border_light)
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.))
                                .text_size(theme::text_px(cx, 12.))
                                .child(
                                    div()
                                        .text_color(palette.text_secondary)
                                        .child("正在下载更新..."),
                                )
                                .child(
                                    div().text_color(palette.text_tertiary).child(progress_text),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(dims::PROGRESS_HEIGHT))
                                .rounded_full()
                                .bg(ep.fill)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(fill_ratio))
                                        .rounded_full()
                                        .bg(ep.primary),
                                ),
                        )
                        .into_any_element(),
                )
            }
            UpdatePhase::Verifying => Some(
                status_banner(
                    cx,
                    ep.primary_light_9,
                    ep.primary_light_8,
                    ep.primary,
                    spinning("update-verify-spin", icon(EpIcon::Loading, 14., ep.primary))
                        .into_any_element(),
                    if is_portable {
                        "正在校验安装包并解压，请稍候..."
                    } else {
                        "正在校验安装包完整性，请稍候..."
                    },
                )
                .into_any_element(),
            ),
            UpdatePhase::ReadyToInstall => Some(
                status_banner(
                    cx,
                    ep.success_light_9,
                    ep.success_light_8,
                    ep.success_dark_2,
                    icon(EpIcon::SuccessFilled, 14., ep.success).into_any_element(),
                    "更新已下载完成，点击「重启并更新」即可静默升级并重启应用。",
                )
                .into_any_element(),
            ),
            UpdatePhase::Installing => Some(
                status_banner(
                    cx,
                    ep.primary_light_9,
                    ep.primary_light_8,
                    ep.primary,
                    spinning(
                        "update-install-spin",
                        icon(EpIcon::Loading, 14., ep.primary),
                    )
                    .into_any_element(),
                    "正在静默升级并重启应用，请稍候...",
                )
                .into_any_element(),
            ),
            UpdatePhase::Error(err) => Some(
                status_banner(
                    cx,
                    ep.danger_light_9,
                    ep.danger_light_8,
                    ep.danger,
                    icon(EpIcon::CircleCloseFilled, 14., ep.danger).into_any_element(),
                    err.clone(),
                )
                .into_any_element(),
            ),
            UpdatePhase::Idle => {
                if updater.supports_self_update() && !updater.can_download() {
                    Some(
                        status_banner(
                            cx,
                            ep.info_light_9,
                            ep.info_light_8,
                            ep.text_secondary,
                            icon(EpIcon::InfoFilled, 14., ep.info).into_any_element(),
                            "未找到适配本机的安装包，请点击「前往下载」手动获取。",
                        )
                        .into_any_element(),
                    )
                } else {
                    None
                }
            }
        }
    }

    fn render_footer(&self, cx: &App) -> impl IntoElement {
        let palette = light();
        let updater = self.updater.read(cx);
        let phase = updater.phase().clone();
        let can_download = updater.can_download();
        let show_self_update = can_download
            || matches!(
                phase,
                UpdatePhase::Downloading { .. }
                    | UpdatePhase::Verifying
                    | UpdatePhase::ReadyToInstall
                    | UpdatePhase::Installing
            );

        let footer = div()
            .flex_none()
            .flex()
            .items_center()
            .px(px(log_dims::FOOTER_PADDING_X))
            .py(px(log_dims::FOOTER_PADDING_Y))
            .bg(palette.bg_secondary)
            .border_t_1()
            .border_color(palette.border);

        if !show_self_update {
            return footer
                .justify_end()
                .gap(px(dims::FOOTER_GAP))
                .child(
                    EpButton::new("update-later")
                        .label("稍后再说")
                        .on_click(|_, window, cx| crate::platform::remove_window(window, cx)),
                )
                .child(
                    EpButton::new("update-open-release")
                        .primary()
                        .label("前往下载")
                        .on_click(|_, _, cx| {
                            let url = update_check::releases_url(cx);
                            cx.open_url(&url);
                        }),
                );
        }

        let is_installing = phase == UpdatePhase::Installing;
        let open_release_btn = EpButton::new("update-open-release")
            .label("前往下载")
            .disabled(is_installing)
            .on_click(|_, _, cx| {
                let url = update_check::releases_url(cx);
                cx.open_url(&url);
            });

        let right_actions: Vec<AnyElement> = match phase {
            UpdatePhase::Idle => vec![
                EpButton::new("update-later")
                    .label("稍后再说")
                    .on_click(|_, window, cx| crate::platform::remove_window(window, cx))
                    .into_any_element(),
                EpButton::new("update-download")
                    .primary()
                    .label("下载更新")
                    .on_click(|_, _, cx| Updater::start_download(cx))
                    .into_any_element(),
            ],
            UpdatePhase::Downloading { .. } => vec![
                EpButton::new("update-cancel")
                    .label("取消下载")
                    .on_click(|_, _, cx| Updater::cancel_download(cx))
                    .into_any_element(),
                EpButton::new("update-downloading")
                    .primary()
                    .loading(true)
                    .label("下载中...")
                    .into_any_element(),
            ],
            UpdatePhase::Verifying => vec![
                EpButton::new("update-later")
                    .label("稍后再说")
                    .on_click(|_, window, cx| crate::platform::remove_window(window, cx))
                    .into_any_element(),
                EpButton::new("update-verifying")
                    .primary()
                    .loading(true)
                    .label("校验中...")
                    .into_any_element(),
            ],
            UpdatePhase::ReadyToInstall => vec![
                EpButton::new("update-later")
                    .label("稍后再说")
                    .on_click(|_, window, cx| crate::platform::remove_window(window, cx))
                    .into_any_element(),
                EpButton::new("update-restart")
                    .primary()
                    .label("重启并更新")
                    .on_click(|_, _, cx| Updater::restart_and_install(cx))
                    .into_any_element(),
            ],
            UpdatePhase::Installing => vec![
                EpButton::new("update-installing")
                    .primary()
                    .loading(true)
                    .label("正在更新...")
                    .into_any_element(),
            ],
            UpdatePhase::Error(_) => vec![
                EpButton::new("update-later")
                    .label("稍后再说")
                    .on_click(|_, window, cx| crate::platform::remove_window(window, cx))
                    .into_any_element(),
                EpButton::new("update-retry")
                    .primary()
                    .label("下载更新")
                    .on_click(|_, _, cx| Updater::start_download(cx))
                    .into_any_element(),
            ],
        };

        footer
            .justify_between()
            .gap(px(dims::FOOTER_GAP))
            .child(open_release_btn)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(dims::FOOTER_GAP))
                    .children(right_actions),
            )
    }
}

fn status_banner(
    cx: &App,
    bg: gpui_kit::Hsla,
    border: gpui_kit::Hsla,
    fg: gpui_kit::Hsla,
    leading: AnyElement,
    text: impl Into<SharedString>,
) -> impl IntoElement {
    div()
        .flex_none()
        .px(px(dims::STATUS_PADDING_X))
        .py(px(dims::STATUS_PADDING_Y))
        .bg(bg)
        .border_t_1()
        .border_color(border)
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(theme::text_px(cx, 12.5))
        .text_color(fg)
        .child(div().flex_none().child(leading))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .child(text.into()),
        )
}

impl Focusable for UpdateWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for UpdateWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = light();
        let is_installing = *self.updater.read(cx).phase() == UpdatePhase::Installing;

        let content = div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(
                div()
                    .id("update-content")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .px(px(log_dims::PADDING_X))
                            .py(px(log_dims::PADDING_Y))
                            .flex()
                            .flex_col()
                            .child(self.render_notes(cx)),
                    ),
            )
            .child(scrollbar::vertical(
                "update-scrollbar",
                &self.scroll,
                &self.scrollbar,
                log_dims::SCROLLBAR,
                palette.border,
                palette.text_tertiary,
            ));

        div()
            .id("update-window")
            .key_context(editor_shortcuts::EDITOR_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_close_action))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .font(theme::ui_font(cx))
            .text_size(theme::text_px(cx, 14.))
            .line_height(relative(theme::LINE_HEIGHT))
            .text_color(palette.text_primary)
            .bg(palette.window_bg)
            .child(WindowTitleBar::new("update-title", TITLE).closable(!is_installing))
            .child(self.render_header(cx))
            .child(content)
            .children(self.render_status(cx))
            .child(self.render_footer(cx))
    }
}

/// 打开版本更新弹窗（单例：已打开时直接带到前台）。
/// `parent`：打开方（默认清单窗口 / 设置窗口 `ChildOf::window`；调试 `None`）。
pub fn open(cx: &mut App, parent: Option<ChildOf>) -> Option<AnyWindowHandle> {
    Updater::ensure_notes_loaded(cx);
    if let Some(existing) = WindowManager::all(cx, WindowKind::Update)
        .into_iter()
        .next()
    {
        let _ = cx.update_window(existing, |_, window, cx| {
            platform::bring_to_front(window, cx)
        });
        return Some(existing);
    }
    editor_shortcuts::init(cx);
    let mut spec = WindowSpec::new(
        TITLE,
        gpui_kit::Bounds::new(Default::default(), logical_size(dims::WIDTH, dims::HEIGHT)),
    );
    spec.min_size = Some(logical_size(dims::MIN_WIDTH, dims::MIN_HEIGHT));
    WindowManager::open_child(
        cx,
        parent.as_ref(),
        WindowKind::Update,
        None,
        spec,
        move |window, cx| cx.new(|cx| UpdateWindow::new(window, cx)),
    )
}
