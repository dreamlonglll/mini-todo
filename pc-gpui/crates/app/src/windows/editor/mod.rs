//! 待办详情 / 编辑窗口（旧 `EditorView.vue`）。规格：`research/ui-editor-windows.md` §2、§3。
//!
//! 窗口 1080×600、可缩放、不透明、无系统标题栏，在打开方所在显示器居中；打开方：主窗口（列表 / 四象限 /
//! 日历 / FAB，模态）、已完成窗口（模态）、托盘（无 owner）。左侧 700（随窗口变宽）是详情或表单，右侧固定 380 是
//! 子任务面板。
//!
//! | 形态 | 条件 | 标题 | 左侧 | 底部栏 | 子任务面板 |
//! |---|---|---|---|---|---|
//! | 只读详情 | `is_view_mode` | 待办详情 | [`view`] | 无 | 可勾选、拖拽排序、查看 |
//! | 编辑已有 | 已有 id | 编辑待办 | [`form`] | 完成任务 / 重新打开 + 取消 + 保存 | 全功能（含导入） |
//! | 新建 | 无 id | 新建待办 | [`form`]（标题自动聚焦） | 取消 + 创建 | 暂存在内存（[`DraftSubtasks`]） |
//!
//! 只读详情点 [编辑] 原地切换（先重新读这条、重拍「加载时的值」），没有切回只读的入口。保存规则（只提交改过的字段、
//! 新建时第二次 update 写重复设置、新建后续步骤失败时原地切成编辑该待办……）见 [`save`]。
//! 快捷键：Esc 关闭、Ctrl/Cmd+Enter 保存（只读时无效），子任务窗口打开期间全部失效。
//!
//! 有未保存的修改时（[`EditorWindow::is_dirty`]），不管怎么关（标题栏 X、「取消」、Esc、Alt+F4 / ⌘W）都先弹「放弃修改」确认，退出应用也先问
//! （`windows::unsaved`）；保存进行中不关。「完成任务」/「重新打开」有修改时先存下来再改状态（[`save`]）。
//!
//! 窗口开着时这条待办可能在别处被改（同步、提醒到点、别的窗口）：`AppState::data_revision` 变了就重新读这一条
//! （[`Load::Follow`]）。只读详情整个跟着刷新；编辑中只刷新子任务面板与完成状态，表单不动（不打断输入），保存时只提交改过的
//! 字段。被别处删掉时保持现在显示的内容，保存会提示"待办不存在"。
//!
//! 「清单」下拉（PRD R8，表单里在「四象限」下面）：新建预选打开方的清单（清单窗口的 FAB / Ctrl+N / 双击空白 = 本清单，
//! 日历双击某天 = 筛选恰好选了一个清单时是它、否则默认清单，托盘 = 默认清单），
//! 建到选中的清单；编辑已有待办预选它的有效清单，只有用户改了选择才提交 `list_id`（契约 §12-6）；清单增删改名时选项跟着刷新。
//! 只读详情显示「所属清单」。
//!
//! 新建的预设（[`NewTodoPreset`]，[`open_new`]）：清单、象限（四象限里双击某个象限；颜色同在表单里点了它）、开始时间（日历双击
//! 某天 = 那天 00:00）。预设在拍"干净快照"之前填进表单，是初始基线：没改过就按 Esc 直接关，不弹确认。

mod desc_dialog;
mod form;
mod save;
mod subtasks;
mod view;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, ScrollHandle,
    Styled as _, Subscription, WeakEntity, Window, div, prelude::FluentBuilder as _, relative,
};
use mini_todo_core::db::{Todo, TodoList};
use mini_todo_core::todo_form::TodoForm;

use super::block::DEFAULT_LIST_ID;
use super::subtask::{DraftSubtasks, SubtaskMode};
use super::unsaved::{self, Edits, KeepsEdits};
use super::{ChildOf, WindowKind, WindowManager, WindowSpec, logical_size};
use crate::db::spawn_db;
use crate::state::{AppState, DEFAULT_TODO_COLOR};
use crate::theme::{self, hex};
use crate::ui::ep_color_picker::{EpColorPicker, EpColorPickerEvent};
use crate::ui::ep_date_picker::{EpDatePicker, EpDatePickerEvent};
use crate::ui::ep_input_number::{EpInputNumber, EpInputNumberEvent};
use crate::ui::ep_popper::Anchor;
use crate::ui::ep_select::{EpSelect, EpSelectEvent, EpSelectOption};
use crate::ui::ep_time_picker::{EpTimePicker, EpTimePickerEvent};
use crate::ui::markdown_editor::{MarkdownEditor, MarkdownEditorEvent};
use crate::ui::markdown_image_viewer::ImageViewer;
use crate::ui::{message, message_box};
use crate::util::datetime::{self, DateTimeKind};
use crate::util::editor_shortcuts::{self, EditorClose, EditorSubmit};

/// 打开方式（`mode=view` 只在有 id 时生效）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditorMode {
    /// 只读详情
    #[default]
    View,
    /// 编辑表单（新建总是编辑）
    Edit,
}

impl EditorMode {
    pub fn parse(value: &str) -> Option<EditorMode> {
        match value {
            "view" => Some(EditorMode::View),
            "edit" => Some(EditorMode::Edit),
            _ => None,
        }
    }
}

pub const WIDTH: f32 = 1080.;
pub const HEIGHT: f32 = 600.;
/// 右侧子任务面板宽度
pub const PANEL_WIDTH: f32 = 380.;

/// 预设色（`PRESET_COLORS`，顺序即显示顺序）
pub const PRESET_COLORS: [(&str, &str); 8] = [
    ("红色", "#EF4444"),
    ("橙色", "#F59E0B"),
    ("黄色", "#EAB308"),
    ("绿色", "#10B981"),
    ("青色", "#06B6D4"),
    ("蓝色", "#3B82F6"),
    ("紫色", "#8B5CF6"),
    ("粉色", "#EC4899"),
];

/// 象限定义（`QUADRANT_INFO`，顺序即选择器网格顺序）：(id, 名称, 颜色)
pub const QUADRANTS: [(i32, &str, u32); 4] = [
    (1, "重要且紧急", 0xEF4444),
    (2, "重要不紧急", 0xF59E0B),
    (3, "紧急不重要", 0x3B82F6),
    (4, "不紧急不重要", 0x10B981),
];

/// 象限颜色（非法象限按默认色）
pub fn quadrant_color(quadrant: i32) -> &'static str {
    match quadrant {
        1 => "#EF4444",
        2 => "#F59E0B",
        3 => "#3B82F6",
        4 => "#10B981",
        _ => DEFAULT_TODO_COLOR,
    }
}

/// `resolveQuadrantColor`：颜色还是旧象限的默认色（用户没改过）时跟随新象限，否则保留
pub fn resolve_quadrant_color(current: Option<&str>, prev: i32, next: i32) -> Option<String> {
    match current {
        Some(c) if theme::is_same_color(c, quadrant_color(prev)) => {
            Some(quadrant_color(next).to_string())
        }
        other => other.map(str::to_string),
    }
}

/// 提前提醒选项（`-1` = 自定义）
pub const NOTIFY_BEFORE_OPTIONS: [(i32, &str); 6] = [
    (0, "准时"),
    (5, "5 分钟前"),
    (15, "15 分钟前"),
    (30, "30 分钟前"),
    (60, "1 小时前"),
    (-1, "自定义"),
];

/// 重复方式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatType {
    #[default]
    Daily,
    Weekly,
    Monthly,
}

impl RepeatType {
    pub fn as_str(self) -> &'static str {
        match self {
            RepeatType::Daily => "daily",
            RepeatType::Weekly => "weekly",
            RepeatType::Monthly => "monthly",
        }
    }

    pub fn parse(value: &str) -> Option<RepeatType> {
        match value {
            "daily" => Some(RepeatType::Daily),
            "weekly" => Some(RepeatType::Weekly),
            "monthly" => Some(RepeatType::Monthly),
            _ => None,
        }
    }

    /// 单位：天 / 周 / 月
    pub fn unit(self) -> &'static str {
        match self {
            RepeatType::Daily => "天",
            RepeatType::Weekly => "周",
            RepeatType::Monthly => "月",
        }
    }

    fn index(self) -> i32 {
        match self {
            RepeatType::Daily => 0,
            RepeatType::Weekly => 1,
            RepeatType::Monthly => 2,
        }
    }

    fn from_index(index: i32) -> RepeatType {
        match index {
            1 => RepeatType::Weekly,
            2 => RepeatType::Monthly,
            _ => RepeatType::Daily,
        }
    }
}

/// 星期（`周一`=1 … `周日`=7）
pub const WEEKDAYS: [(u8, &str); 7] = [
    (1, "周一"),
    (2, "周二"),
    (3, "周三"),
    (4, "周四"),
    (5, "周五"),
    (6, "周六"),
    (7, "周日"),
];

/// 新建待办的预设（打开方带来的初始值：清单窗口的 FAB / Ctrl+N / 双击空白、四象限的象限、日历双击的日期）。
/// 预设是表单的初始基线：什么都没改就按 Esc 不算"有未保存的修改"
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTodoPreset {
    /// 「清单」下拉预选的清单（已经不在了时建到默认清单）
    pub list_id: i64,
    /// 预选的象限（1~4，其它值忽略）；颜色按「在表单里点了这个象限」的规则跟着变（[`preset_quadrant_color`]）
    pub quadrant: Option<i32>,
    /// 开始时间（规范存储格式 `YYYY-MM-DD HH:MM:SS`，无法识别时忽略）
    pub start_time: Option<String>,
}

impl Default for NewTodoPreset {
    fn default() -> Self {
        Self::in_list(DEFAULT_LIST_ID)
    }
}

impl NewTodoPreset {
    /// 只预选清单
    pub fn in_list(list_id: i64) -> Self {
        Self {
            list_id,
            quadrant: None,
            start_time: None,
        }
    }

    /// 预选象限
    pub fn with_quadrant(mut self, quadrant: i32) -> Self {
        self.quadrant = Some(quadrant);
        self
    }

    /// 预填开始时间
    pub fn with_start_time(mut self, start_time: impl Into<String>) -> Self {
        self.start_time = Some(start_time.into());
        self
    }
}

/// 新建表单的（象限, 颜色）：从空表单（象限 4、默认色）出发，有预选象限时等同在表单里点了它
/// （颜色还是默认色，跟着变成该象限的颜色，同 [`resolve_quadrant_color`]）
pub fn preset_quadrant_color(quadrant: Option<i32>) -> (i32, Option<String>) {
    const BLANK_QUADRANT: i32 = 4;
    let blank_color = Some(DEFAULT_TODO_COLOR);
    match quadrant.filter(|q| (1..=4).contains(q)) {
        Some(q) => (q, resolve_quadrant_color(blank_color, BLANK_QUADRANT, q)),
        None => (BLANK_QUADRANT, blank_color.map(str::to_string)),
    }
}

/// 清单（id、名称），按 `AppState::lists` 的顺序（`sortOrder`、id）
fn list_entries(lists: &[TodoList]) -> Vec<(i64, String)> {
    lists.iter().map(|l| (l.id, l.name.clone())).collect()
}

/// 「清单」下拉的选项
fn list_options(lists: &[(i64, String)]) -> Vec<EpSelectOption<i64>> {
    lists
        .iter()
        .map(|(id, name)| EpSelectOption::new(*id, name.clone()))
        .collect()
}

/// 清单列表变了之后「清单」下拉的（选择, 预选）：预选的清单不在了（被删除）→ 默认清单（它的待办已移到 / 兜底到
/// 默认清单）；选中的清单不在了 → 回到预选。都还在就不动
pub(crate) fn reconcile_list_choice(
    selected: i64,
    original: i64,
    exists: impl Fn(i64) -> bool,
) -> (i64, i64) {
    let original = if exists(original) {
        original
    } else {
        DEFAULT_LIST_ID
    };
    let selected = if exists(selected) { selected } else { original };
    (selected, original)
}

/// `"1,3,5"` → `[1, 3, 5]`（只留 1..=7）
pub fn parse_weekdays(value: Option<&str>) -> Vec<u8> {
    value
        .unwrap_or_default()
        .split(',')
        .filter_map(|s| s.trim().parse::<u8>().ok())
        .filter(|d| (1..=7).contains(d))
        .collect()
}

/// 重新读这条待办的原因，按"结果要做的事"从少到多排序：读取在途时又要读，合并成要做得多的那个（只采用最后一次读到的）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Load {
    /// 库里的数据变了（同步、提醒、别的窗口）：跟着刷新；读不到（被别处删掉）就保持现在显示的内容
    Follow,
    /// 本窗口改了子任务，或保存只成功了一半：同样只是刷新，读不到要提示
    Refresh,
    /// 刚打开：填表单
    Open,
    /// 点了「编辑」：填上最新的内容再进编辑态，读不到就留在只读
    Edit,
}

/// 编辑窗口视图
pub struct EditorWindow {
    // ---- 身份与模式 ----
    /// 可变：新建后若后续步骤失败会原地切成该 id（§3.8）
    todo_id: Option<i64>,
    is_view_mode: bool,
    /// 已加载的待办（子任务列表与完成状态的来源）
    todo: Option<Todo>,
    images_dir: Arc<PathBuf>,
    focus: FocusHandle,

    // ---- 表单 ----
    title: Entity<InputState>,
    description: Entity<MarkdownEditor>,
    color: Option<String>,
    color_picker: Entity<EpColorPicker>,
    quadrant: i32,
    /// 「清单」下拉（选项 = `AppState` 的清单，按清单顺序；清单增删改名时跟着刷新，见 [`Self::on_app_state_changed`]）
    list_select: Entity<EpSelect<i64>>,
    /// 下拉现在选的清单（新建时建到它）
    list_id: i64,
    /// 下拉选项对应的清单（id、名称），判断清单列表有没有变
    known_lists: Vec<(i64, String)>,
    notify_before: i32,
    is_custom_notify_before: bool,
    notify_before_select: Entity<EpSelect<i32>>,
    custom_notify_before: Entity<EpInputNumber>,
    notify_date: Entity<EpDatePicker>,
    notify_time: Entity<EpTimePicker>,
    start_date: Entity<EpDatePicker>,
    start_time: Entity<EpTimePicker>,
    end_date: Entity<EpDatePicker>,
    end_time: Entity<EpTimePicker>,
    repeat_enabled: bool,
    repeat_type: RepeatType,
    repeat_type_select: Entity<EpSelect<i32>>,
    repeat_interval: Entity<EpInputNumber>,
    repeat_weekdays: Vec<u8>,
    repeat_month_day: Entity<EpInputNumber>,
    /// 加载完（新建：填好预设）那一刻的整张表单，从控件里读出来的。与它不同 = 有未保存的修改；保存已有待办时只提交不同的
    /// 字段。`list_id` 是「清单」预选的清单：新建 = 打开方（清单窗口的 FAB：本清单；托盘 / 日历：默认清单），已有待办 =
    /// 加载时的有效清单（归属未知的预选默认清单，没改就不能写成 1；契约 §12-6）
    loaded: TodoForm,
    /// 在途的读取（合并后的原因）与序号：只采用最后一次读到的
    loading: Option<Load>,
    load_seq: u64,
    /// 上次读这条待办时的 `AppState::data_revision`
    seen_revision: u64,
    saving: bool,
    updating_complete: bool,

    // ---- 子任务 ----
    drafts: Entity<DraftSubtasks>,
    add_input: Entity<InputState>,
    renaming: Option<subtasks::Renaming>,
    hovered_row: Option<i64>,
    /// 每行子任务上一帧的位置（拖影对齐整行）
    row_bounds: Rc<RefCell<HashMap<i64, Bounds<Pixels>>>>,
    import_menu_open: bool,
    import_anchor: Anchor,
    /// 拖拽排序中的当前顺序（`None` = 没在拖）
    drag_order: Option<Vec<i64>>,
    dragging: Option<i64>,
    subtask_window: Option<AnyWindowHandle>,

    // ---- 浮层 ----
    desc_dialog: Option<desc_dialog::DescDialog>,
    image_viewer: Option<Entity<ImageViewer>>,
    form_scroll: ScrollHandle,
    view_scroll: ScrollHandle,
    panel_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EditorWindow {
    pub fn new(
        todo_id: Option<i64>,
        preset: NewTodoPreset,
        mode: EditorMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let new_list_id = preset.list_id;
        let images_dir = Arc::new(mini_todo_core::db::paths::images_dir());
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("请输入待办标题")
                .validate(|text, _| text.chars().count() <= 100)
        });
        let description = cx.new(|cx| {
            MarkdownEditor::new("editor-desc", images_dir.clone(), Some((5, 12)), window, cx)
        });
        let predefine = PRESET_COLORS.iter().map(|(_, c)| c.to_string()).collect();
        let color_picker =
            cx.new(|cx| EpColorPicker::new("editor-color", window, cx).predefine(predefine));
        let notify_before_select = cx.new(|cx| {
            EpSelect::new("editor-notify-before", window, cx).with_options(
                NOTIFY_BEFORE_OPTIONS
                    .iter()
                    .map(|(v, l)| EpSelectOption::new(*v, *l))
                    .collect(),
            )
        });
        let custom_notify_before = cx.new(|cx| {
            EpInputNumber::new("editor-custom-before", 15, 1, 1440, window, cx)
                .with_suffix("分钟前")
        });
        let notify_date =
            cx.new(|cx| EpDatePicker::new("editor-notify-date", "选择日期", window, cx));
        let notify_time = cx.new(|cx| EpTimePicker::new("editor-notify-time", "时间", window, cx));
        let start_date =
            cx.new(|cx| EpDatePicker::new("editor-start-date", "开始日期", window, cx));
        let start_time = cx.new(|cx| EpTimePicker::new("editor-start-time", "时间", window, cx));
        let end_date = cx.new(|cx| EpDatePicker::new("editor-end-date", "截止日期", window, cx));
        let end_time = cx.new(|cx| EpTimePicker::new("editor-end-time", "时间", window, cx));
        let repeat_type_select = cx.new(|cx| {
            EpSelect::new("editor-repeat-type", window, cx).with_options(vec![
                EpSelectOption::new(0, "每天"),
                EpSelectOption::new(1, "每周"),
                EpSelectOption::new(2, "每月"),
            ])
        });
        let repeat_interval =
            cx.new(|cx| EpInputNumber::new("editor-repeat-interval", 1, 1, 99, window, cx));
        let repeat_month_day =
            cx.new(|cx| EpInputNumber::new("editor-repeat-day", 1, 1, 31, window, cx));
        let app_state = AppState::global(cx);
        let (known_lists, list_id) = {
            let state = app_state.read(cx);
            let known_lists = list_entries(&state.lists);
            // 已有待办：先按本地副本里的有效清单（加载完成后 `fill_form` 再按库里的定一次）；
            // 新建：打开方的清单，它已经不在了（刚被删除）时建到默认清单
            let list_id = match todo_id.and_then(|id| state.todo(id)) {
                Some(todo) => state.effective_list_id(todo),
                None if known_lists.iter().any(|(id, _)| *id == new_list_id) => new_list_id,
                None => DEFAULT_LIST_ID,
            };
            (known_lists, list_id)
        };
        let list_select = cx.new(|cx| {
            EpSelect::new("editor-list", window, cx).with_options(list_options(&known_lists))
        });
        let drafts = cx.new(|_| DraftSubtasks::default());
        let add_input = cx.new(|cx| InputState::new(window, cx).placeholder("添加子任务..."));

        let mut subscriptions = vec![
            cx.observe(&drafts, |_, _, cx| cx.notify()),
            cx.observe_global::<WindowManager>(|this, cx| {
                // 子任务窗口关了：遮罩去掉、快捷键恢复
                if let Some(handle) = this.subtask_window
                    && WindowManager::kind_of(cx, handle.window_id()).is_none()
                {
                    this.subtask_window = None;
                }
                cx.notify();
            }),
            cx.subscribe_in(&title, window, |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &description,
                window,
                |_, _, _: &MarkdownEditorEvent, _, cx| cx.notify(),
            ),
            cx.subscribe_in(
                &color_picker,
                window,
                |this, _, event: &EpColorPickerEvent, _, cx| {
                    let EpColorPickerEvent::Change(color) = event;
                    this.color = color.clone();
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &notify_before_select,
                window,
                |this, _, event: &EpSelectEvent<i32>, window, cx| {
                    if let EpSelectEvent::Change(Some(value)) = event {
                        this.on_notify_before_change(*value, window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &custom_notify_before,
                window,
                |_, _, _: &EpInputNumberEvent, _, cx| cx.notify(),
            ),
            cx.subscribe_in(
                &repeat_type_select,
                window,
                |this, _, event: &EpSelectEvent<i32>, _, cx| {
                    if let EpSelectEvent::Change(Some(value)) = event {
                        this.repeat_type = RepeatType::from_index(*value);
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &list_select,
                window,
                |this, _, event: &EpSelectEvent<i64>, _, cx| {
                    if let EpSelectEvent::Change(Some(value)) = event {
                        this.list_id = *value;
                        cx.notify();
                    }
                },
            ),
            cx.observe_in(&app_state, window, |this, state, window, cx| {
                this.on_app_state_changed(state, window, cx)
            }),
            cx.subscribe_in(
                &repeat_interval,
                window,
                |_, _, _: &EpInputNumberEvent, _, cx| cx.notify(),
            ),
            cx.subscribe_in(
                &repeat_month_day,
                window,
                |_, _, _: &EpInputNumberEvent, _, cx| cx.notify(),
            ),
            cx.subscribe_in(
                &add_input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    // 只响应无修饰的 Enter（`@keydown.enter.exact`）；Ctrl+Enter 由窗口保存待办
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    } => this.add_subtask(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
        ];
        // 日期清空时对应的时间选择器禁用（保留旧值）
        for (date, time) in [
            (notify_date.clone(), notify_time.clone()),
            (start_date.clone(), start_time.clone()),
            (end_date.clone(), end_time.clone()),
        ] {
            let time_for_date = time.clone();
            subscriptions.push(cx.subscribe_in(
                &date,
                window,
                move |_, _, event: &EpDatePickerEvent, _, cx| {
                    let EpDatePickerEvent::Change(value) = event;
                    let disabled = value.is_none();
                    time_for_date.update(cx, |t, cx| t.set_disabled(disabled, cx));
                    cx.notify();
                },
            ));
            subscriptions.push(cx.subscribe_in(
                &time,
                window,
                |_, _, _: &EpTimePickerEvent, _, cx| cx.notify(),
            ));
        }
        for time in [&notify_time, &start_time, &end_time] {
            time.update(cx, |t, cx| t.set_disabled(true, cx));
        }

        let focus = cx.focus_handle();
        let is_view_mode = mode == EditorMode::View && todo_id.is_some();
        // 新建：预选的象限与它的颜色；已有待办加载完成前先按空表单
        let (quadrant, color) =
            preset_quadrant_color(preset.quadrant.filter(|_| todo_id.is_none()));
        let mut this = Self {
            todo_id,
            is_view_mode,
            todo: None,
            images_dir,
            focus,
            title,
            description,
            color,
            color_picker,
            quadrant,
            list_select,
            list_id,
            known_lists,
            notify_before: 15,
            is_custom_notify_before: false,
            notify_before_select,
            custom_notify_before,
            notify_date,
            notify_time,
            start_date,
            start_time,
            end_date,
            end_time,
            repeat_enabled: false,
            repeat_type: RepeatType::Daily,
            repeat_type_select,
            repeat_interval,
            repeat_weekdays: Vec::new(),
            repeat_month_day,
            loaded: TodoForm::default(),
            loading: None,
            load_seq: 0,
            seen_revision: app_state.read(cx).data_revision(),
            saving: false,
            updating_complete: false,
            drafts,
            add_input,
            renaming: None,
            hovered_row: None,
            row_bounds: Rc::default(),
            import_menu_open: false,
            import_anchor: Anchor::new(),
            drag_order: None,
            dragging: None,
            subtask_window: None,
            desc_dialog: None,
            image_viewer: None,
            form_scroll: ScrollHandle::new(),
            view_scroll: ScrollHandle::new(),
            panel_scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        if todo_id.is_none() {
            this.apply_start_preset(preset.start_time.as_deref(), window, cx);
        }
        this.sync_controls(window, cx);
        this.install_image_click(cx);
        unsaved::guard(window, cx);
        // 组件创建时先按空表单（新建：含预设）拍一次：加载完成前、新建没改过预设时按 Esc 不会误报
        this.loaded = this.form_values(cx);

        if todo_id.is_some() {
            window.focus(&this.focus, cx);
            this.load_todo(Load::Open, window, cx);
        } else {
            this.title.update(cx, |state, cx| state.focus(window, cx));
        }
        this
    }

    /// 系统窗口标题：已有待办 `待办详情`，新建 `新建待办`
    pub fn os_title(todo_id: Option<i64>) -> &'static str {
        if todo_id.is_some() {
            "待办详情"
        } else {
            "新建待办"
        }
    }

    /// `isEdit`：是已存在的待办
    fn is_edit(&self) -> bool {
        self.todo_id.is_some()
    }

    fn header_title(&self) -> &'static str {
        if self.is_view_mode {
            "待办详情"
        } else if self.is_edit() {
            "编辑待办"
        } else {
            "新建待办"
        }
    }

    // ------------------------------------------------------------------
    // 表单派生值
    // ------------------------------------------------------------------

    fn form_notify_at(&self, cx: &App) -> Option<String> {
        datetime::compose_date_time(
            self.notify_date.read(cx).value().as_deref(),
            self.notify_time.read(cx).value().as_deref(),
            DateTimeKind::Notify,
        )
    }

    fn form_start_time(&self, cx: &App) -> Option<String> {
        datetime::compose_date_time(
            self.start_date.read(cx).value().as_deref(),
            self.start_time.read(cx).value().as_deref(),
            DateTimeKind::Start,
        )
    }

    fn form_end_time(&self, cx: &App) -> Option<String> {
        datetime::compose_date_time(
            self.end_date.read(cx).value().as_deref(),
            self.end_time.read(cx).value().as_deref(),
            DateTimeKind::End,
        )
    }

    fn custom_before(&self, cx: &App) -> i32 {
        self.custom_notify_before.read(cx).value()
    }

    fn repeat_interval_value(&self, cx: &App) -> i32 {
        self.repeat_interval.read(cx).value()
    }

    fn repeat_month_day_value(&self, cx: &App) -> i32 {
        self.repeat_month_day.read(cx).value()
    }

    /// 存储形式的描述
    fn description_value(&self, cx: &App) -> String {
        self.description.read(cx).value(cx)
    }

    /// 「保存」有东西要写：表单改过，或有还没建成的子任务
    fn needs_save(&self, cx: &App) -> bool {
        self.form_values(cx) != self.loaded || self.has_pending_subtasks(cx)
    }

    /// 还没建成的子任务：暂存的，或「添加子任务」框里键入了还没回车的（保存时一起建）
    fn has_pending_subtasks(&self, cx: &App) -> bool {
        !self.drafts.read(cx).items.is_empty() || self.has_typed_subtask(cx)
    }

    /// 关掉窗口会丢东西：除了 [`Self::needs_save`]，还有放大编辑弹窗里没「确定」的草稿、键入了还没提交的文字（行内改名、日期 / 时间框）
    fn is_dirty(&self, cx: &App) -> bool {
        self.needs_save(cx)
            || self.desc_draft_changed(cx)
            || self.rename_changed(cx)
            || [&self.notify_date, &self.start_date, &self.end_date]
                .into_iter()
                .any(|p| p.read(cx).has_uncommitted_text(cx))
            || [&self.notify_time, &self.start_time, &self.end_time]
                .into_iter()
                .any(|p| p.read(cx).has_uncommitted_text(cx))
    }

    /// 日期 / 时间框里刚键入、还没失焦的内容也算进表单（面板随之收起）
    fn commit_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for picker in [&self.notify_date, &self.start_date, &self.end_date] {
            picker.update(cx, |p, cx| p.commit_typed(window, cx));
        }
        for picker in [&self.notify_time, &self.start_time, &self.end_time] {
            picker.update(cx, |p, cx| p.commit_typed(window, cx));
        }
    }

    /// 清单列表或待办变了：库里的数据变了就重新读这一条（[`Load::Follow`]）；刷新「清单」下拉的选项，选中 / 预选的清单被删除时按
    /// [`reconcile_list_choice`] 退回；只读详情显示待办现在的有效清单
    fn on_app_state_changed(
        &mut self,
        state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let revision = state.read(cx).data_revision();
        if self.seen_revision != revision {
            self.seen_revision = revision;
            self.load_todo(Load::Follow, window, cx);
        }
        let (lists, live) = {
            let state = state.read(cx);
            // 按本窗口读到的那条算：开着本窗口时 `AppState` 里的待办不重拉，可能是旧的
            let live = self
                .todo
                .as_ref()
                .filter(|_| self.is_view_mode)
                .map(|todo| state.effective_list_id(todo));
            (list_entries(&state.lists), live)
        };
        let (selected, original) = match live {
            Some(live) => (live, live),
            None => reconcile_list_choice(self.list_id, self.loaded.list_id, |id| {
                lists.iter().any(|(l, _)| *l == id)
            }),
        };
        let lists_changed = lists != self.known_lists;
        if !lists_changed && selected == self.list_id && original == self.loaded.list_id {
            return;
        }
        if lists_changed {
            let options = list_options(&lists);
            self.list_select
                .update(cx, |select, cx| select.set_options(options, cx));
            self.known_lists = lists;
        }
        self.list_id = selected;
        // 清单只看"改没改"：预选的清单被删除、两者一起回到默认清单时不算修改
        self.loaded.list_id = original;
        self.list_select
            .update(cx, |select, cx| select.set_value(Some(selected), cx));
        cx.notify();
    }

    /// 把表单值推到各控件（加载后 / 初始化）
    fn sync_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let color = self.color.clone();
        self.color_picker
            .update(cx, |picker, cx| picker.set_value(color, cx));
        let select_value = if self.is_custom_notify_before {
            -1
        } else {
            self.notify_before
        };
        self.notify_before_select
            .update(cx, |select, cx| select.set_value(Some(select_value), cx));
        let repeat_index = self.repeat_type.index();
        self.repeat_type_select
            .update(cx, |select, cx| select.set_value(Some(repeat_index), cx));
        let list_id = self.list_id;
        self.list_select
            .update(cx, |select, cx| select.set_value(Some(list_id), cx));
        let _ = window;
    }

    /// 新建的开始时间预设（日历双击某天）：拆成日期 / 时间选择器的值，与加载已有待办（[`Self::fill_form`]）同一套规则；
    /// 无法识别时什么都不填
    fn apply_start_preset(
        &mut self,
        start_time: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(parts) = datetime::split_date_time(start_time, DateTimeKind::Start) else {
            return;
        };
        self.start_date
            .update(cx, |p, cx| p.set_value(Some(&parts.date), window, cx));
        self.start_time.update(cx, |p, cx| {
            p.set_value(Some(&parts.time), window, cx);
            p.set_disabled(false, cx);
        });
    }

    fn on_notify_before_change(
        &mut self,
        value: i32,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if value == -1 {
            self.is_custom_notify_before = true;
            self.notify_before = self.custom_before(cx);
        } else {
            self.is_custom_notify_before = false;
            self.notify_before = value;
        }
        cx.notify();
    }

    /// 点象限：颜色还是旧象限默认色时跟随新象限
    fn select_quadrant(&mut self, quadrant: i32, cx: &mut Context<Self>) {
        self.color = resolve_quadrant_color(self.color.as_deref(), self.quadrant, quadrant);
        self.quadrant = quadrant;
        let color = self.color.clone();
        self.color_picker
            .update(cx, |picker, cx| picker.set_value(color, cx));
        cx.notify();
    }

    fn select_color(&mut self, color: &str, cx: &mut Context<Self>) {
        self.color = Some(color.to_string());
        let value = self.color.clone();
        self.color_picker
            .update(cx, |picker, cx| picker.set_value(value, cx));
        cx.notify();
    }

    // ------------------------------------------------------------------
    // 加载
    // ------------------------------------------------------------------

    /// 从库里重新读这条待办。子任务面板与完成状态总是换成最新的；表单在刚打开、只读、点「编辑」时按最新的重填并重拍
    /// 「加载时的值」，编辑中不动
    fn load_todo(&mut self, load: Load, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.todo_id else {
            return;
        };
        let load = self.loading.map_or(load, |pending| pending.max(load));
        self.loading = Some(load);
        self.load_seq += 1;
        let seq = self.load_seq;
        let task = spawn_db(cx, move |db| mini_todo_core::todo::get(db, id));
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.load_seq != seq {
                    return;
                }
                this.loading = None;
                let todo = match result {
                    Ok(todo) => todo,
                    Err(e) if load == Load::Follow => {
                        log::warn!("[editor] 刷新待办 {id} 失败: {e}");
                        return;
                    }
                    Err(e) => return message::error_with(window, cx, "加载待办失败", &e),
                };
                // 没变就不重填（免得只读详情里选中的文字、滚动位置平白丢掉）
                let stale = this.is_view_mode && this.todo.as_ref() != Some(&todo);
                if stale || load >= Load::Open {
                    this.fill_form(&todo, window, cx);
                    this.loaded = this.form_values(cx);
                }
                if load == Load::Edit {
                    this.is_view_mode = false;
                }
                this.todo = Some(todo);
                cx.notify();
            });
        })
        .detach();
    }

    /// 只读详情的「编辑」
    fn begin_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_todo(Load::Edit, window, cx);
    }

    /// 用加载的待办重建表单
    fn fill_form(&mut self, todo: &Todo, window: &mut Window, cx: &mut Context<Self>) {
        self.title
            .update(cx, |s, cx| s.set_value(todo.title.clone(), window, cx));
        let description = todo.description.clone().unwrap_or_default();
        self.description
            .update(cx, |d, cx| d.set_value(&description, window, cx));
        self.color = Some(todo.color.clone());
        self.quadrant = todo.quadrant;
        // 有效清单（归属未知 / 清单不存在 → 默认清单）；没改就不提交（契约 §12-6）
        self.list_id = AppState::global(cx).read(cx).effective_list_id(todo);
        self.notify_before = todo.notify_before;

        for (value, kind, date, time) in [
            (
                todo.notify_at.clone(),
                DateTimeKind::Notify,
                self.notify_date.clone(),
                self.notify_time.clone(),
            ),
            (
                todo.start_time.clone(),
                DateTimeKind::Start,
                self.start_date.clone(),
                self.start_time.clone(),
            ),
            (
                todo.end_time.clone(),
                DateTimeKind::End,
                self.end_date.clone(),
                self.end_time.clone(),
            ),
        ] {
            let parts = datetime::split_date_time(value.as_deref(), kind);
            let (d, t) = match parts {
                Some(p) => (Some(p.date), Some(p.time)),
                None => (None, None),
            };
            date.update(cx, |p, cx| p.set_value(d.as_deref(), window, cx));
            time.update(cx, |p, cx| {
                p.set_value(t.as_deref(), window, cx);
                p.set_disabled(d.is_none(), cx);
            });
        }

        if ![0, 5, 15, 30, 60].contains(&todo.notify_before) {
            self.is_custom_notify_before = true;
            let v = todo.notify_before;
            self.custom_notify_before
                .update(cx, |n, cx| n.set_value(v, window, cx));
        } else {
            self.is_custom_notify_before = false;
        }

        self.repeat_enabled = todo.repeat_enabled;
        self.repeat_type = todo
            .repeat_type
            .as_deref()
            .and_then(RepeatType::parse)
            .unwrap_or_default();
        let interval = if todo.repeat_interval > 0 {
            todo.repeat_interval
        } else {
            1
        };
        self.repeat_interval
            .update(cx, |n, cx| n.set_value(interval, window, cx));
        self.repeat_weekdays = parse_weekdays(todo.repeat_weekdays.as_deref());
        let day = todo.repeat_month_day.filter(|d| *d > 0).unwrap_or(1);
        self.repeat_month_day
            .update(cx, |n, cx| n.set_value(day, window, cx));
        self.sync_controls(window, cx);
    }

    /// 旧 `enterEditState`：新建 / 保存成功后视为"编辑该待办"。`saved` = 已经写进库的表单值，之后再保存只提交与它不同的
    fn enter_edit_state(&mut self, todo: Todo, saved: TodoForm) {
        self.todo_id = Some(todo.id);
        self.loaded = saved;
        self.todo = Some(todo);
    }

    // ------------------------------------------------------------------
    // 关闭 / 快捷键
    // ------------------------------------------------------------------

    /// 子任务窗口打开期间窗口级快捷键全部失效
    fn shortcuts_enabled(&self, cx: &App) -> bool {
        self.subtask_window
            .is_none_or(|h| WindowManager::kind_of(cx, h.window_id()).is_none())
    }

    /// 有弹出层（下拉、日期 / 时间 / 颜色面板、导入菜单）就先关掉它，返回是否关了
    fn close_popups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut closed = false;
        if self.import_menu_open {
            self.import_menu_open = false;
            closed = true;
        }
        for picker in [&self.notify_date, &self.start_date, &self.end_date] {
            if picker.read(cx).is_open() {
                picker.update(cx, |p, cx| p.close(cx));
                closed = true;
            }
        }
        for picker in [&self.notify_time, &self.start_time, &self.end_time] {
            if picker.read(cx).is_open() {
                picker.update(cx, |p, cx| p.close(window, cx));
                closed = true;
            }
        }
        for select in [&self.notify_before_select, &self.repeat_type_select] {
            if select.read(cx).is_open() {
                select.update(cx, |s, cx| s.close(cx));
                closed = true;
            }
        }
        if self.list_select.read(cx).is_open() {
            self.list_select.update(cx, |s, cx| s.close(cx));
            closed = true;
        }
        if self.color_picker.read(cx).is_open() {
            self.color_picker.update(cx, |p, cx| p.close(cx));
            closed = true;
        }
        if closed {
            cx.notify();
        }
        closed
    }

    /// 有弹出层挡着、不响应 Ctrl+Enter：下拉、颜色面板、导入菜单打开时还没选定。日期 / 时间面板不算：点进输入框就会自动打开，
    /// 算上的话键入之后按 Ctrl+Enter 永远没有反应；`handle_save` 会先提交键入的内容并收起它们
    fn popup_blocks_submit(&self, cx: &App) -> bool {
        self.import_menu_open
            || self.notify_before_select.read(cx).is_open()
            || self.repeat_type_select.read(cx).is_open()
            || self.list_select.read(cx).is_open()
            || self.color_picker.read(cx).is_open()
    }

    fn on_close_action(&mut self, _: &EditorClose, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shortcuts_enabled(cx) {
            return;
        }
        if message_box::is_open(window, cx) {
            return;
        }
        if let Some(viewer) = self.image_viewer.take() {
            viewer.update(cx, |v, cx| v.close(cx));
            // 预览打开时拿走了焦点：还给窗口，否则之后的 Esc / Ctrl+Enter 派发不到本窗口
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        if self.desc_dialog.is_some() {
            self.cancel_desc_dialog(window, cx);
            return;
        }
        if self.renaming.is_some() {
            // 只取消行内改名，不关窗口；焦点还给窗口
            self.renaming = None;
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        if self.close_popups(window, cx) {
            return;
        }
        self.request_close(window, cx);
    }

    fn on_submit_action(&mut self, _: &EditorSubmit, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shortcuts_enabled(cx)
            || self.is_view_mode
            || self.desc_dialog.is_some()
            || self.image_viewer.is_some()
            || message_box::is_open(window, cx)
            || self.popup_blocks_submit(cx)
        {
            return;
        }
        self.handle_save(window, cx);
    }

    /// 图片预览（描述渲染里点图片）
    fn install_image_click(&mut self, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let handler: crate::ui::markdown::ImageClickHandler =
            std::rc::Rc::new(move |paths, index, window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.open_image_viewer(paths, index, window, cx)
                });
            });
        self.description
            .update(cx, |d, _| d.set_on_image_click(handler));
    }

    fn open_image_viewer(
        &mut self,
        paths: Vec<PathBuf>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let viewer = cx.new(|cx| ImageViewer::new(paths, index, window, cx));
        self._subscriptions
            .push(cx.observe_in(&viewer, window, |this, viewer, window, cx| {
                // 预览自己关掉（关闭按钮）：焦点还给窗口（预览打开时拿走了焦点，见 on_close_action）
                if viewer.read(cx).is_closed() && this.image_viewer.take().is_some() {
                    window.focus(&this.focus, cx);
                    cx.notify();
                }
            }));
        self.image_viewer = Some(viewer);
        cx.notify();
    }

    fn open_subtask_window(
        &mut self,
        subtask_id: i64,
        mode: SubtaskMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.shortcuts_enabled(cx) {
            return;
        }
        let parent = ChildOf::window(window, cx);
        let handle = if self.is_edit() {
            super::subtask::open(cx, Some(parent), subtask_id, mode)
        } else {
            if !self
                .drafts
                .read(cx)
                .items
                .iter()
                .any(|s| s.id == subtask_id)
            {
                return;
            }
            super::subtask::open_draft(cx, Some(parent), self.drafts.clone(), subtask_id, mode)
        };
        let Some(handle) = handle else {
            message::error(window, cx, "打开子任务窗口失败");
            return;
        };
        self.subtask_window = Some(handle);
        // 编辑模式关闭后只刷新当前待办（不重建表单）
        if mode == SubtaskMode::Edit && self.is_edit() {
            let weak = cx.entity().downgrade();
            let editor_window = window.window_handle();
            WindowManager::on_closed(cx, handle, move |cx| {
                let _ = editor_window.update(cx, |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| this.load_todo(Load::Refresh, window, cx));
                });
            });
        }
        cx.notify();
    }
}

impl KeepsEdits for EditorWindow {
    fn edits(&self, cx: &App) -> Edits {
        if self.saving || self.updating_complete {
            Edits::Saving
        } else if !self.is_view_mode && self.is_dirty(cx) {
            Edits::Unsaved
        } else {
            Edits::Clean
        }
    }

    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 行内改名失焦就提交，关窗也算离开
        if let Some(id) = self.renaming.as_ref().map(|r| r.id()) {
            self.commit_rename(id, window, cx);
        }
        self.commit_typed(window, cx);
        self.close_popups(window, cx);
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 子任务窗口开着（系统的关闭请求仍会发到这里）：先处理它
        if WindowManager::focus_modal_child(cx, window.window_handle().window_id()) {
            return;
        }
        unsaved::close_or_confirm(self, window, cx);
    }
}

impl gpui_kit::Focusable for EditorWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for EditorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 拖拽排序结束（包括拖到窗口外放下）：提交当前顺序
        if self.drag_order.is_some() && !cx.has_active_drag() {
            cx.defer_in(window, |this, window, cx| this.finish_drag(window, cx));
        }
        let palette = theme::light();
        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.render_header(cx))
            .child(if self.is_view_mode {
                self.render_view(cx).into_any_element()
            } else {
                self.render_form(window, cx).into_any_element()
            })
            .when(!self.is_view_mode, |this| {
                this.child(self.render_footer(cx))
            });
        let viewer = self.image_viewer.clone();
        let dialog = self
            .desc_dialog
            .is_some()
            .then(|| self.render_desc_dialog(window, cx).into_any_element());
        let import_menu = self.render_import_menu(window, cx);
        div()
            .id("editor-window")
            .key_context(editor_shortcuts::EDITOR_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_close_action))
            .on_action(cx.listener(Self::on_submit_action))
            .relative()
            .size_full()
            .flex()
            .font(theme::ui_font(cx))
            .text_size(theme::text_px(cx, 14.))
            .line_height(relative(theme::LINE_HEIGHT))
            .text_color(palette.text_primary)
            .bg(hex(0xFFFFFF))
            .child(left)
            .child(self.render_panel(window, cx))
            .children(import_menu)
            .children(super::modal_overlay(window, cx, 0.15))
            .children(dialog)
            .children(viewer.map(|v| div().absolute().inset_0().child(v)))
    }
}

/// 打开编辑窗口。`parent`：打开方（清单 / 日历窗口 `ChildOf::window(window, cx)`；托盘 `ChildOf::handle(默认清单窗口, cx).unowned()`；
/// 截图调试 `None`）。`todo_id = None` 为新建（「清单」下拉预选默认清单，没有别的预设；清单 / 日历窗口新建用 [`open_new`]）。
/// 打开方已有模态子窗口时只把它带到前台、返回 `None`。
pub fn open(
    cx: &mut App,
    parent: Option<ChildOf>,
    todo_id: Option<i64>,
    mode: EditorMode,
) -> Option<AnyWindowHandle> {
    open_with(cx, parent, todo_id, NewTodoPreset::default(), mode)
}

/// 新建待办，表单按 `preset` 预填（清单窗口的 FAB / Ctrl+N / 双击空白：本清单，四象限另带象限；日历双击某天：开始时间 +
/// 按筛选定的清单）。预设算作初始基线，不算未保存的修改
pub fn open_new(
    cx: &mut App,
    parent: Option<ChildOf>,
    preset: NewTodoPreset,
) -> Option<AnyWindowHandle> {
    open_with(cx, parent, None, preset, EditorMode::Edit)
}

fn open_with(
    cx: &mut App,
    parent: Option<ChildOf>,
    todo_id: Option<i64>,
    preset: NewTodoPreset,
    mode: EditorMode,
) -> Option<AnyWindowHandle> {
    editor_shortcuts::init(cx);
    let mode = if todo_id.is_none() {
        EditorMode::Edit
    } else {
        mode
    };
    let spec = WindowSpec::new(
        EditorWindow::os_title(todo_id),
        gpui_kit::Bounds::new(Default::default(), logical_size(WIDTH, HEIGHT)),
    );
    WindowManager::open_child(
        cx,
        parent.as_ref(),
        WindowKind::Editor,
        None,
        spec,
        |window, cx| cx.new(|cx| EditorWindow::new(todo_id, preset, mode, window, cx)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quadrant_color_follows_only_untouched_defaults() {
        // 新建默认色 = 象限 4 色：点"重要且紧急"颜色跟着变
        assert_eq!(
            resolve_quadrant_color(Some("#10B981"), 4, 1).as_deref(),
            Some("#EF4444")
        );
        // 大小写 / 空白不影响判断
        assert_eq!(
            resolve_quadrant_color(Some(" #10b981 "), 4, 2).as_deref(),
            Some("#F59E0B")
        );
        // 手动挑过的颜色保留
        assert_eq!(
            resolve_quadrant_color(Some("#6366F1"), 2, 1).as_deref(),
            Some("#6366F1")
        );
        assert_eq!(resolve_quadrant_color(None, 2, 1), None);
    }

    #[test]
    fn preset_quadrant_picks_the_same_color_as_clicking_it() {
        // 没有预设：空表单（象限 4、默认色）
        assert_eq!(
            preset_quadrant_color(None),
            (4, Some(DEFAULT_TODO_COLOR.to_string()))
        );
        // 预选象限 = 在空表单里点了它：默认色跟着变成该象限色
        for (q, _, color) in QUADRANTS {
            let expected = resolve_quadrant_color(Some(DEFAULT_TODO_COLOR), 4, q);
            assert_eq!(preset_quadrant_color(Some(q)), (q, expected.clone()));
            assert!(theme::is_same_color(
                expected.as_deref().unwrap(),
                &format!("#{color:06X}")
            ));
        }
        // 非法象限忽略
        assert_eq!(preset_quadrant_color(Some(0)), preset_quadrant_color(None));
        assert_eq!(preset_quadrant_color(Some(5)), preset_quadrant_color(None));
    }

    #[test]
    fn new_todo_preset_defaults_to_the_default_list() {
        assert_eq!(
            NewTodoPreset::default(),
            NewTodoPreset {
                list_id: DEFAULT_LIST_ID,
                quadrant: None,
                start_time: None,
            }
        );
        let preset = NewTodoPreset::in_list(7)
            .with_quadrant(2)
            .with_start_time("2026-11-12 00:00:00");
        assert_eq!(preset.list_id, 7);
        assert_eq!(preset.quadrant, Some(2));
        assert_eq!(preset.start_time.as_deref(), Some("2026-11-12 00:00:00"));
    }

    #[test]
    fn start_preset_round_trips_through_the_pickers() {
        // 日历双击某天的预设：拆成选择器的值，再合回来是同一个规范时间（保存出来的就是它）
        let parts =
            datetime::split_date_time(Some("2026-11-12 00:00:00"), DateTimeKind::Start).unwrap();
        assert_eq!(
            (parts.date.as_str(), parts.time.as_str()),
            ("2026-11-12", "00:00")
        );
        assert_eq!(
            datetime::compose_date_time(Some(&parts.date), Some(&parts.time), DateTimeKind::Start)
                .as_deref(),
            Some("2026-11-12 00:00:00")
        );
    }

    #[test]
    fn list_choice_falls_back_when_its_list_is_deleted() {
        let exists = |ids: &'static [i64]| move |id| ids.contains(&id);
        // 都还在：不动（含用户改过的选择）
        assert_eq!(reconcile_list_choice(7, 8, exists(&[1, 7, 8])), (7, 8));
        // 选中的清单被删：回到预选
        assert_eq!(reconcile_list_choice(7, 8, exists(&[1, 8])), (8, 8));
        // 预选的清单被删（它的待办移到默认清单）：预选改成默认清单，没改过的选择跟着回去
        assert_eq!(reconcile_list_choice(8, 8, exists(&[1, 7])), (1, 1));
        // 用户改到的清单还在：保留
        assert_eq!(reconcile_list_choice(7, 8, exists(&[1, 7])), (7, 1));
    }

    #[test]
    fn overlapping_loads_keep_the_strongest_reason() {
        // 点「编辑」后数据又变了（或反过来）：合并后仍然要进编辑态
        assert_eq!(Load::Follow.max(Load::Edit), Load::Edit);
        assert_eq!(Load::Edit.max(Load::Follow), Load::Edit);
        // 刚打开还没读完就变了：仍按刚打开处理（要填表单，读不到要提示）
        assert_eq!(Load::Open.max(Load::Follow), Load::Open);
        assert_eq!(Load::Refresh.max(Load::Follow), Load::Refresh);
    }

    #[test]
    fn list_options_keep_the_list_order() {
        let lists = vec![(1, "待办清单".to_string()), (7, "工作".to_string())];
        let options = list_options(&lists);
        assert_eq!(options.len(), 2);
        assert_eq!((options[1].value, options[1].label.as_ref()), (7, "工作"));
    }

    #[test]
    fn weekdays_parse_and_filter() {
        assert_eq!(parse_weekdays(Some("1,3,5")), vec![1, 3, 5]);
        assert_eq!(parse_weekdays(Some("0, 2,8,x,7")), vec![2, 7]);
        assert!(parse_weekdays(None).is_empty());
        assert!(parse_weekdays(Some("")).is_empty());
    }
}
