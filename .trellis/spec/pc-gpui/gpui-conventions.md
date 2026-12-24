# GPUI 约定（`pc-gpui/crates/app`）

> app crate 的可执行约定。来源：`pc-gpui/crates/app/README.md` §3「约定」与 §2.1「维护规则」、
> `.trellis/tasks/archive/2026-10/10-15-gpui-rewrite/research/gpui-api.md` §0「结论速览」，以及实现过程中踩过的坑。
> 版本：`gpui-kit =0.7.3`（re-export gpui-pre 0.3.9、gpui-pre-platform、gpui-base 0.7.3、gpui-component 0.7.3）。
> API 以本机 `~/.cargo/registry/src/index.crates.io-*/gpui-pre-0.3.9`、`gpui-pre-windows-0.3.9`、`gpui-pre-macos-0.3.9`、
> `gpui-pre-apple-0.3.9`、`gpui-component-0.7.3` 等源码为准——gpui-pre 是 Zed 的每周快照，网上的示例、文档常常对不上这个版本。
> macOS 专属约定见 §2.15（任务 `10-16-macos-package`；mac 平台层没有真机验收，结论来自源码与 CI 的 macOS runner）。
> 接口清单（`AppState` 方法、`WindowManager`、`ui::*` 控件、`platform::*`、`services::*`）见 app README §4，这里不重复。

---

## 1. Scope / Trigger

- 任何 `pc-gpui/crates/app/**` 的改动。
- 尤其：新窗口种类、新控件、动到 `platform/` / `services/window_mode.rs` / `services/fences.rs`、改 `theme.rs`、
  新 debug 开关、升级 `gpui-kit`；任何 `cfg(target_os = "macos")` 代码与 `cfg(not(windows))` 分支（它们在 mac 上会被编译、运行，§2.15）。

---

## 2. 规则

### 2.1 阻塞调用一律放后台，回前台用 `WeakEntity`

- `mini-todo-core` 的函数**全部阻塞**（SQLite / 文件 / 网络 / Shell）。在前台（事件处理、`render`、`update`）里直接调用会卡住
  **所有**窗口（同一个 GPUI 主线程）。
- 数据库：`db::spawn_db(cx, |db| mini_todo_core::…)`（需要 `Arc<Database>` 时 `spawn_db_arc`），返回 `Task<Result<T, String>>`；
  其它阻塞工作：`cx.background_executor().spawn(async move { … })`。
- 回前台：在 `cx.spawn` / `cx.spawn_in(window, …)` 的 async 块里 `this.update(cx, …)` / `this.update_in(cx, …)`
  （`WeakEntity`，返回 `Result`，视图已关闭时是 `Err`，忽略即可）。**不要**用 `AsyncApp::update` 去碰可能已销毁的实体
  （app 已释放时 panic）。
- `Task` 被 drop 即取消：要么存进视图字段，要么 `.detach()`。`Subscription` 同理（存进 `_subscriptions`）。
- 跨窗口共享的写操作走 `AppState` 的方法（`create_todo` / `update_todo` / …，内部已放后台并维护本地副本），不要在窗口里
  自己 `spawn_db` 写待办再手动刷新。
- `reqwest::blocking`（core 的同步 / 节假日 / 版本检查）不能在 tokio runtime 里调用；app 不引入 tokio。
- **带 `owner_hwnd` 的收纳箱移动**（`fence::delete`、`fence::items::{move_in, restore, move_to}`）绝不在 UI 主线程调用：
  系统的"需要管理员权限 / 文件正在使用"对话框以收纳箱窗口为父窗口，会同步给主线程发消息，主线程阻塞等待时死锁。
  macOS 不用 `owner_hwnd`，但「文件与文件夹」隐私授权框、下载 iCloud 云端文件、跨卷复制同样阻塞调用线程，规则相同。
  HWND 在主线程取好（`isize`），移动派到后台。

### 2.2 App 借用期间禁止同步 Win32 调用（`platform` 延后）

- `SetWindowPos` / `ShowWindow` / 改 style / `SendMessage` 会**同步**进入 GPUI 的窗口过程（`WM_MOVE` / `WM_SIZE` / `WM_ACTIVATE`…）。
  如果此刻 App 正被借用（事件处理、`update` 闭包、`render`），GPUI 拿不到 App，只能丢掉这次几何变化 → 窗口尺寸 / 位置状态错乱，
  模态移动循环里甚至 panic。
- `platform::*(window, cx, …)` 形式（接收 `&Window`）的**写操作已自动延后**到下一个前台任务，可以在事件处理里直接调用。
- `platform::Hwnd` 上的方法、`platform::embed::*`、`subclass::set_flag` 是**立即执行**的原始调用：只能在 `cx.spawn` 的 async 块里、
  `update` 闭包**之外**调用（200ms 守护轮询、窗口模式切换都是这么写的）。
- 读操作（`GetWindowRect`、显示器枚举、光标位置）不发消息，随时可调。
- 任何**模态**系统调用（同步拖窗循环、同步文件 / 取色对话框）都不能在事件处理里直接调：`platform::file_dialog` / `fence_win::choose_color`（Windows；
  mac 的取色面板非模态，在前台任务里显示后轮询，§2.15）
  已放独立线程，`begin_window_drag` 已延后。
- 窗口代码里**不直接写 Win32 / AppKit**：新能力加在 `platform/`（`windows.rs` 实现 + `macos/` 实现 + `fallback.rs` 的 no-op / 近似 +
  `mod.rs` 跨平台签名；mac 的分层见 §2.15）。macOS 的 `setFrame:` 等同样会同步触发 GPUI 回调，本节规则对 mac 一样成立。
- 子类化窗口过程只用 `SetWindowSubclass`（`platform/subclass.rs`），**不要碰 `GWLP_USERDATA`**（GPUI 用它存窗口状态）。
- GPUI 建窗后**不会**改写 ex style（tao 会），所以旧版为对抗 tao `apply_diff` 写的排队重申不需要；但 GPUI 的缩放热区与
  `WindowControlArea` 命中测试按**建窗时**的 `is_resizable` 计算，没有运行时开关 → 运行时锁定位置 / 尺寸用
  `platform::set_geometry_locked`（子类化 `WM_NCHITTEST` / `WM_SYSCOMMAND`），永远不可缩放的窗口建窗时就给 `resizable: false`。
- 不要给 GPUI 窗口加 `WS_EX_LAYERED`（与 DirectComposition 透明冲突）；不要设 `GPUI_DISABLE_DIRECT_COMPOSITION`（透明失效）。
- **几何一律按客户区（= 可见区域）**：GPUI 窗口在左 / 右 / 下有系统的不可见边框（96 DPI 下各 8px；不可缩放、`PopUp` 的窗口也有——
  没有 `WS_POPUP` 的顶层窗口会被系统补上 `WS_CAPTION`），只有顶边被 GPUI 的 `WM_NCCALCSIZE` 去掉。旧 Tauri 版（已删除）的无边框窗口外框 = 客户区，
  库里的清单 / 日历窗口与收纳箱几何、通知的定位算法沿用它，都是客户区。摆窗用 `platform::set_client_rect_physical` / `set_client_position_physical`
  或 `Hwnd::set_client_rect` / `set_client_position`，读用 `client_rect_physical` / `Hwnd::client_rect`；外框（`window_rect_physical`、
  `Hwnd::rect` / `set_rect`）只用于换算。
- GPUI 建窗时 `calculate_window_rect` 把只在底部的边框高度对半分到上下，按 `WindowOptions.window_bounds` 建出的客户区比请求的高
  `height_offset / 2`（96 DPI 下 4px，e2e N02 / 默认清单窗口居中 y=236）。`windows::open_window` 建好后统一按客户区校正一次
  （`WindowSpec::client_rect` 给精确物理矩形，否则 `bounds` × 目标显示器缩放），窗口代码不要再各写一遍。
- 不要子类化 `WM_NCCALCSIZE` 去掉这圈边框：GPUI 只在建窗和 `WM_DPICHANGED` 时缓存边框差值（`border_offset`），之后改边框会让它的
  `WM_GETMINMAXINFO` 最小尺寸、`resize`、`window_bounds` 都按旧差值算错。代价是外框外沿那圈不可见边框仍会接住鼠标（`HTBORDER`）。
- **GPUI 窗口不带 `WS_SYSMENU`**：GPUI 建出的无标题栏窗口（`WindowKind::PopUp` 除外，它本来就没有）带 `WS_SYSMENU`、被系统补上
  `WS_CAPTION`，标题栏样式还在（只是 `WM_NCCALCSIZE` 把客户区顶边拉到窗口顶），DWM 照常在右上角布置系统标题栏按钮
  （`DWMWA_CAPTION_BUTTON_BOUNDS` 非空）并画在客户区内容之下——DirectComposition 透明窗口（收纳箱、深色半透明的清单 / 日历窗口）的半透明处
  会透出一个系统 ×，激活时还带红底。`windows::open_window` 建好后在客户区校正的同一个延后任务里先对**所有**窗口
  `Hwnd::set_system_menu(false)`（排在窗口代码自己的 Win32 操作之前，隐藏建窗的收纳箱显示时已经没有按钮），窗口代码不要再各写一遍，
  运行时改样式也不要把它加回来。只去这一位：`WS_CAPTION` / `WS_MINIMIZEBOX` / `WS_MAXIMIZEBOX` / `WS_THICKFRAME` 不动（外框 ↔ 客户区换算、
  窗口模式、任务栏单击最小化、标题栏双击最大化靠它们）；`WS_SYSMENU` 不改边框厚度，GPUI 缓存的 `border_offset` 仍然有效。代价是
  没有系统菜单（Alt+Space、标题栏右键菜单）；其余系统行为实测不受影响（Win11 26H2，2026-10-16）：普通模式单击任务栏按钮最小化 / 还原
  （S08）、标题栏双击最大化 / 还原（S01）、Win+↑ / Win+↓、拖到屏幕顶边贴靠最大化、Alt+F4。GPUI 运行期不改写 `WS_SYSMENU`（只有本项目不用的 `toggle_fullscreen` 整体重写样式），不加守护，
  由 Windows e2e（W 组、S01–S03 / S07 / S08、F01、N01 断言无 `WS_SYSMENU` 且按钮区宽度为 0；S01 真实双击最大化、S08 真实单击任务栏按钮
  最小化）兜底。

### 2.3 拖动窗口

- Windows 上 `window.start_window_move()` 是**空操作**。
- 普通标题栏（编辑 / 子任务 / 已完成 / 设置等窗口）：`ui::title_bar::drag_region()` 作为标题栏（`relative()`）的**第一个子元素**；
  Windows 上走 `WindowControlArea::Drag` → `HTCAPTION`（系统拖动：贴边分屏、可缩放窗口双击最大化），其它平台 `start_window_move()`。
  它按下时调 `gpui_kit::base::GlobalState::suppress_text_selection`（同 gpui-component 的按钮）：GPUI 把 `WM_NCLBUTTONDOWN` 也派发成
  MouseDown，窗口级文字选择会从这里开始，而系统拖动循环吞掉松手（收不到 MouseUp），选择一直"按着"，松手后鼠标移进可选中的只读 Markdown
  就开始选中文字。自己写的系统拖动区同样要这样做。
  **清单 / 日历窗口不用它**：与收纳箱一样自绘移动 + 窗口内 8 个缩放手柄（`windows::block::BlockDrag`，建窗 `resizable: false`），
  代价是没有 Aero Snap、没有标题栏双击最大化。
- 拖动区之上的**可交互元素必须 `.occlude()`**（`EpButton` 已是），否则 Windows 上点它变成拖窗口；纯文字不用。
- 不可拖动的状态：`drag_region` 的窗口不放拖动区即可（`WindowSpec` 不暴露 GPUI 的 `is_movable`，保持默认 `true`；
  设成 `false` 会让 Drag 区整体失效）；清单 / 日历窗口锁定时 `BlockDrag::title_bar(.., can_move = false, ..)` 不挂拖动、
  `resize_handles(false, ..)` 不出手柄。
- `platform::begin_window_drag(window, cx)`（Windows：延后执行 `ReleaseCapture` + `WM_NCLBUTTONDOWN/HTCAPTION`；macOS / Linux
  `start_window_move`）进的是**系统**拖动循环，到松手前改不了位置、拿不到中间状态（macOS 没有任何钩子）。目前没有调用方。
- 拖动中要改位置（吸附对齐）、或要"移动超过 3px 才拖"（收纳箱标题栏：双击改名）：**自绘拖动**，与缩放手柄同一套——
  按下记光标（`platform::cursor_position_physical()`，屏幕物理坐标；Linux 取不到时用窗口坐标 + 窗口原点 × 系数）与客户区起点（有阈值的
  移动在超过阈值、开始移动时才读起点）；
  `on_drag(Marker, |_, _, _, cx| cx.new(|_| EmptyView))` + `on_drag_move::<Marker>`（捕获阶段、不看悬停；Windows 上 GPUI 按下时已
  `SetCapture`，macOS 的 mouseDragged 一直发给按下的窗口，光标出了窗口也收得到）；每次移动算目标几何，`cx.on_next_frame` 每帧最多摆一次
  （`platform::set_client_position_physical` / `set_client_rect_physical`，已延后）；松手（`on_mouse_up` + `on_mouse_up_out` 都挂）后等最后一帧
  落地（16ms）再读客户区。注意 GPUI 拖动的副作用：
  - 拖动在移动超过 2px 时开始，之后这次按下**不再算单击**（拖完不会误触发 `on_click`）。阈值比 2px 大的手势（收纳箱"超过 3px 才拖"）
    里的双击不能靠 `on_click`——第二下手抖 2~3px 就收不到：在 `on_mouse_down` 记下 `click_count`，松手时自己按距离判断（`on_title_mouse_up`）。
  - 拖动期间所有元素都**不算悬停**（`on_hover(false)`，松手后再报 `true`）：要保持悬停外观 / 悬停状态机的，在 `on_hover` 里
    `cx.has_active_drag()` 且是自己的拖动手势时压下这次"离开"，松手后再按光标核对一次（收纳箱的 `on_hover_changed` / `resync_hover_after_drag`）。
  - `active_drag` 是全应用的，只在 MouseUp 时清掉（任何窗口的松手都会清）：没收到松手时（捕获被拿走）要在之后不带左键的 `on_drag_move` 里
    自己 `cx.stop_active_drag(window)`，被别处清掉时在根元素的 `on_mouse_move` 里收尾。

  - **手柄的层次**：收纳箱的手柄在内容之上且 `occlude()`；清单 / 日历窗口的手柄放在**标题栏之后、内容之前**、不 `occlude()`——标题栏区域的
    边与角在最上面能缩放，其余边上内容在上面（列表滚动条滑块按下即 `stop_propagation`，照常能拖；轨道与留白处缩放），手柄按下时
    `stop_propagation`（标题栏不会同时开始拖动、根元素的收尾监听收不到）。子元素顺序：**标题栏 → `resize_handles` → 内容 → 遮罩 → 高亮叠层**。
  - 清单名双击改名：`BlockDrag::is_double_click_release(position)`（按下时 `click_count >= 2` 且上一次按下没拖动窗口；松手离按下点不超过 3px），
    清单名不 `occlude()`，在它上面按下照样拖窗口；锁定时不挂拖动、双击照样改名。
  - 清单 / 日历窗口的 `observe_window_bounds` 里 `!drag.is_busy()` 才 `window_mode::schedule_save`（拖动中不防抖保存，松手 16ms 后直接保存一次）。

  实现：`windows/fence/mod.rs`（`on_title_drag_move` / `resize_move`）、`windows/block.rs`（清单 / 日历窗口的 `BlockDrag` / `BlockDragHost`），
  公共部分 `windows/drag.rs`（阈值、缩放矩形、光标换算、按客户区摆窗、手柄、高亮叠层），吸附 `windows/snap.rs` + `services/snap.rs`；
  契约见 [backend/desktop-fences.md](../backend/desktop-fences.md)「移动」「吸附」。

### 2.4 窗口外观、透明与 Root

- 所有窗口都经 `WindowManager::open_child`（或底层 `windows::open_window`）打开：它负责 `WindowSpec::options()`（无系统标题栏、
  尺寸 / 最小尺寸 / 显示器）、`Root` 包装、登记、模态关系与 owner。不要直接 `cx.open_window`——没有 `gpui_kit::base::Root` 时
  gpui-component 控件与 `UiLayer`（消息 / 确认框）不工作甚至 panic。
- 透明窗口（清单 / 日历窗口 / 通知 / 收纳箱）：`spec.transparent = true`，`open_window` 会把 Root 背景覆盖为 `transparent_black()`
  （Root 默认铺主题背景色）；圆角底色由视图自己画。其它窗口不透明白底。
- Xvfb 截图里透明像素是黑色（无合成器），对照时忽略圆角外的四个角；真实透明效果只能在 Windows 上看（e2e W01 / I05 取色）。

### 2.5 z 序靠绘制顺序；弹层画在窗口内

- GPUI **没有 z-index**：后绘制者在上（子元素顺序）。遮罩 `windows::modal_overlay(window, cx, alpha)` 必须是打开方 `render` 的
  **最后一个**子元素（打开方要 `cx.observe_global::<WindowManager>(|_, cx| cx.notify())`）。
- 浮层（下拉、日期 / 时间 / 颜色面板、菜单）统一走 `ui::ep_popper::popper`（`deferred(anchored())`，画在本帧最后）：触发元素里放
  `anchor.measure()`，打开时在 render 末尾追加 `popper(..)`。消息与确认框由 `UiLayer` 插件画在 Root 之上，窗口视图不用管。
- **弹层只能画在本窗口内**（Windows 后端不支持 `WindowKind::AnchoredPopup`，本应用也不为弹层开系统窗口）：放不下时 `popper` 翻转、
  水平夹回窗口；在小窗口（清单窗口 380×600、最小 320×400，收纳箱、通知 320×120）里设计弹层时先确认放得下（`max_height`、换方向）。
- 右键菜单 / 级联子菜单：`Anchor::at(point)` 零尺寸锚点（按下位置；`contains` 恒为假），子菜单 `Placement::RightStart`（侧边弹出不画箭头，
  右边放不下翻到左边，再放不下夹回窗口）。主菜单的 `on_dismiss` 用 `window.mouse_position()` 排除子菜单外框（点在子菜单上不算主菜单外），
  子菜单的锚点是主菜单外框；窗口失活时收起（清单窗口的行右键「移动到 ▸」`list_window/row_menu.rs`、清单名右键菜单、日历筛选下拉）。
- 圆角容器**裁不掉**子元素的背景（GPUI 内容遮罩只有矩形）：贴边的子元素自己带对应圆角。
- GPUI 的外阴影会透过半透明背景显示（CSS 不会）：带阴影的浅色块用 `theme::editor_theme::tint(color, alpha)` 的等效不透明色。

### 2.5.1 外部文件拖入：用 `ui::external_drop`，不要用 `on_drop::<ExternalPaths>`

- gpui-pre 0.3.9 把系统文件拖放转成鼠标事件（`Entered` / `Pending` → `MouseMove`，`Submit` → `MouseUp`），但输入模态按转换前的
  `FileDrop` 判断、不会变成"鼠标"；`on_drop` 只在 `hitbox.is_hovered` 时触发，而 `is_hovered` 在键盘模态下恒为 false。拖放期间鼠标被
  拖放源捕获，目标窗口收不到真实的鼠标移动——于是窗口里最后一次输入是键盘时（收纳箱改名回车后、Markdown 编辑器里打完字）
  **第一次拖入的松手被静默丢掉**，`drag_over` / 悬停状态残留（e2e F10；Linux XDND 同样复现）。
- 放置区：视图构造时 `ExternalDrop::new()`，render 里 `drop.attach(root, DropScope::Window | Element, on_drop, on_exit)`（`on_drag_move`
  记路径 + 窗口级 `MouseUp` / `FileDropEvent::Exited` 监听，命中检测用不看模态的 `should_handle_scroll`）。悬停反馈照常用
  `on_drag_move::<ExternalPaths>` / `drag_over`（它们不看模态）。

### 2.5.2 悬停才挂载的操作条：按下不能传给带 `on_click` 的父元素

- gpui-pre 0.3.9 的 `on_hover`：元素记着未结束的按下（有 `on_click` / `on_drag` 才会记）时，收到任何一条 `MouseMove` 都报 `false`
  （`elements/div.rs:3170`），位移为 0 也算；按住不动则保持 `true`。
- 所以"父行 `on_click` + `on_hover` 决定是否挂载子按钮"有坑：按下子按钮 → 按住时鼠标动一下 → 父行 `on_hover(false)` → 下一帧子按钮被卸载，
  它的 MouseUp 监听也没了 → 松手只有父行的点击成立，子按钮 `on_click` 里的 `stop_propagation` 没有机会执行。现象是偶发点错：
  移动后隔一帧以上才松手时触发（清单窗口点「完成」却打开详情）。
- 做法：在条件挂载的容器上拦下左键按下。鼠标监听在 Bubble 阶段倒序派发（子元素先于父元素，`window.rs:5958`），按钮仍能记下按下，
  父元素不再记下，也就不会失去悬停：

  ```rust
  div()
      .id(("todo-actions", id as u64))
      .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
      .child(button)
  ```

- 不要用 `occlude()`：父元素会失去悬停，条件挂载的容器一悬停就消失、闪烁。
- 拦下后的行为：点容器的空隙不再触发父元素的 `on_click`；按下按钮、滑到父元素上再松手，两边都不触发。
- 不受影响的写法：按钮一直挂载、只调 `opacity`（`windows/completed.rs`），或父元素没有 `on_click`（`windows/editor/subtasks.rs`）。
- 测试：e2e 的 `W.click` 按住期间不产生鼠标移动，测不出这个问题。要覆盖就在按下和松手之间发一条鼠标移动，隔一帧以上（≥ 16ms）再松手。

### 2.6 图片与图标

- 本地图片用 `img(PathBuf)` / `&Path`。`img("C:\\a.png")` 这种 `&str` 会被当成 URI（`C:` 被解析成 scheme）。
- 图片进 App 级资源缓存，文件变了不会自动刷新：缓存键里带上会变的东西（收纳箱图标键 = 路径 + 修改时间 + 档位），或 `remove_asset`。
- Markdown 图片：存储形式 `minitodo-image://<name>`，渲染经 `util::image_ref::resolve_image_path` 映射到本机 images 目录
  （`ui::markdown` 已处理，基于 `gpui_kit::base::TextView::markdown(..).image_source(..)`）；文件名经 `is_safe_image_name` 校验。
  段落顶层的图片（独占段落、与文字同段）由 `ui::markdown` 自己排（原始尺寸、`max-width: 100%`、与文字垂直居中，同旧版
  `inline-block` + `vertical-align: middle`）：TextView 自己画的行内图片没有宽高属性时只有 0.75 行高、也不受容器宽度约束，不要交给它。
  显示尺寸存在 alt 后缀里（`![alt|300](…)` / `![alt|300x200](…)`，Obsidian 写法，旧版本忽略后缀按原始尺寸显示）；
  编辑排版的拖动手柄松手后由 `ui::markdown_editor::ImageResizer`（描述框渲染结果与放大编辑弹窗的预览共用）按 mdast 的字节位置
  整段重写这张图片的源码（`markdown::image_source`；改写前核对输入框里那段文字与渲染时的一致——弹窗预览有 300ms 防抖），
  引用式图片（`![alt][ref]`）与表格 / 链接里的图片没有手柄。图片单击打开预览时 `stop_propagation`，编辑器不会顺带切到源码。
  `img` 放进定了宽高比的框里时，要给 `img` 自己显式设同样的 `aspect_ratio`（再 `ObjectFit::Fill`）：没设时 GPUI 用原图比例，taffy 按它
  算出的自动最小高度会让图片撑出框外、压住下一段（`|300x100` 这种比原图更宽更矮的尺寸）。
  拖动手柄时 `DragMoveEvent.bounds` 是**上一帧**排出来的大小，真实鼠标的移动比重绘快、两帧之间会来好几次：不能拿"最新请求的宽度 > 图片框的宽"
  判断碰到了容器宽度（会把还没重绘的旧宽度当上限，一次拖动只能放大一点）。宽度上限取图片所在行的宽度（行也挂 `on_drag_move`，
  `ImageResizeEvent::Container`，第一次移动就拿到）；隐藏桌面 e2e 用连发、不等重绘的移动复现。
- 图片预览（`ImageViewer`）打开时拿走焦点：关闭它的每条路径（Esc 的 `on_close_action`、预览自己的关闭按钮触发的 observe）都要
  `window.focus(&self.focus, cx)` 还给窗口，否则之后的 Esc / Ctrl+Enter 派发不到窗口的 key context（编辑 / 只读详情 / 子任务窗口）。
- 粘贴图片：`ui::markdown_editor::paste_images`（描述框与放大编辑弹窗的源码框共用）在 `input::Paste` 的**捕获阶段**处理
  （先于输入框；gpui-component 的 `on_paste` 钩子只在 GPUI 读出了剪贴板时才调用）；新的源码框要支持粘贴图片就在包住
  `Textarea` 的元素上挂同样的 `capture_action`。Windows 上用 `platform::clipboard::read` 直接读剪贴板：gpui-pre-windows 0.3.9 只取枚举到的第一个
  图片格式（截图工具先放 `CF_DIB`，拿到未压缩位图，4K 截图超过 20MB）、不认 `image/png` 等 MIME 名格式（整个剪贴板读成空、粘贴静默失败）。
  位图在后台转成 PNG 再保存；复制的文件里有图片时只插入文件。
- SVG 是单色蒙版，**必须设颜色才会绘制**：一律 `ui::icon::icon(EpIcon::X, size, color)`。新图标：SVG 放进
  `assets/icons/{ep,app}/`（EP 图标文件名与 `@element-plus/icons-vue` 的 kebab-case 一致），在 `assets.rs` 表里加一行。禁止 emoji。
- 链接点击走 `util::file_link::handle_link_click`（协议白名单）；`cx.open_url` 本身不做任何校验。直接用 gpui-base `TextView` 渲染
  用户内容时必须接管 `on_link_click`，否则它默认直接 `open_url`（`ui::markdown` 已处理，新的渲染入口不要绕过它）。

### 2.7 字体与 theme token 是唯一来源

- 颜色 / 尺寸 / 圆角 / 间距 / 阴影 / 时长**只从 `theme.rs` 取**；新增 token 加到对应窗口的分节（清单 / 日历窗口调色板 `light()` /
  `Palette::for_main`、Element Plus `ep()` / `ep_menu(dark)`、`settings_tokens()`、`fence_tokens()`、`editor_theme::*`），数值照抄 UI 规格。
  界面代码里不写字面量颜色。
- 两套调色板：应用自绘部分 `#3B82F6` 系（`light()` / `Palette`），Element Plus 控件 `#409EFF` 系（`ep()`）；以 UI 规格标注为准。
  深色主题只作用于清单 / 日历窗口，按窗口各自的日 / 夜（`AppState::palette_for(key)`）；窗口里的下拉菜单（行右键、清单名右键、日历筛选）
  跟着用 EP 暗黑模式的弹层色（`theme::ep_menu(dark)`、`ep_popper::frame_for(dark)`、`EpDropdownMenu::dark(bool)`；不透明，不用窗口的半透明底色）；
  收纳箱「更多」、编辑窗口导入菜单、各种选择器面板仍是浅色。
- 每个窗口根元素：`.font(theme::ui_font(cx))`、`.text_size(theme::text_px(cx, 14.))`、`.line_height(relative(theme::LINE_HEIGHT))`（收纳箱基准字号为 `theme::FENCE_FONT_SIZE_BASE` = 13px）。
  字体与字号（`todo_font_family`、`todo_font_size`，12~20，默认 14）全局生效：启动前 `block_windows::load_startup_snapshot` 与运行时 `AppState::{reload_app_settings, set_todo_font}` 统一调用 `theme::apply_user_font(cx, family, size)`，同步全局 `UserTypography` 与 gpui-component `Theme`（并刷新所有窗口）。
  `theme::ui_font(cx)` 优先使用用户配置的字体族，并以平台默认字体栈作为回退（Windows `Segoe UI` + `Microsoft YaHei`；macOS `.SystemUIFont` + `PingFang SC`；Linux `Liberation Sans` + `Noto Sans CJK SC`）；Markdown 源码 / 代码块（`editor_theme::mono_font(cx)`）与引用块（`editor_theme::serif_font(cx)`）同样优先用户字体族。
  各控件与窗口中的字号统一经 `theme::text_px(cx, base)` / `theme::scaled_size(cx, base)` 按 `user_size / 14` 等比缩放（默认 14px 时精确等于原值），CSS `font-weight: 600` → `theme::WEIGHT_SEMIBOLD`，`500` → Regular。
- gpui-component 的主题在 `theme::init` 里已调成 Element Plus（primary `#409EFF`、前景 `#606266`、边框 `#DCDFE6`、圆角 6 / 4、
  无焦点外环、默认字号 14，并随 `apply_user_font` 同步更新）；不要用 gpui-component 默认外观去"近似"。
- 文案逐字照抄规格（包括标点与空格）。

### 2.8 控件复用（`ui/`）

- 每种 Element Plus 控件**只有一个实现**：`EpButton`、`EpInput`、`ep_popper`、`EpSelect`、`EpDropdownMenu`、`EpSwitch`、`EpCheckbox`、
  `EpColorPicker`、`EpRadioButtons`、`EpSlider`、`EpInputNumber`、`EpDatePicker` / `EpTimePicker`、`markdown*`、`tooltip`、
  `message`、`message_box`、`WindowTitleBar`、`scrollbar`。缺能力就给现有控件加 builder 方法，不要在窗口里另写一份。
- 新控件：`ui/` 下单独文件，在 `ui/mod.rs` 的表里登记，并加进控件样例窗口（`windows/gallery.rs`，`MINI_TODO_DEBUG_OPEN=gallery`）。
- 有状态控件（`InputState`、`EpSelect`、`EpColorPicker`……）在**构造视图时**创建，不要在 `render` 里 `cx.new`。
- 失败提示：`ui::message::error_with(window, cx, "保存待办失败", &err)`（= 旧 `notifyError`，含 200 字截断）；确认框：
  `ui::message_box::confirm(..)`（回调在确认框关闭之后执行）。

### 2.9 跨窗口状态与刷新（替代 Pinia + Tauri 事件）

- 所有窗口同在一个进程、一个 `App`：跨窗口共享的状态放 `AppState`（`Entity` + Global，注明由谁维护），视图
  `cx.observe(&state, |_, _, cx| cx.notify())`；只属于某个窗口的状态放在该窗口的视图实体里。旧 Tauri 事件到新机制的映射见
  `info.md` §3.2（`sync-completed` → `apply_sync_report`，`data-imported` → 重新加载，`subtask-memory-*` → `Entity<DraftSubtasks>`……）。
- 拉列表只经 `AppState::fetch_todos` / `reload_todos` / `refresh_if_changed`：**单飞 + 过期丢弃**（拉取期间有本地写操作则丢弃并补拉）。
- 任一清单 / 日历窗口有模态子窗口时列表不重拉（`WindowManager::any_block_has_modal_child`），5 秒轮询与同步完成后改走 `AppState::watch_changes`
  （只读变更计数）。开着的待办详情 / 子任务窗口观察 `AppState::data_revision`，变了就在后台重读自己那一条：只读时跟着刷新，编辑中不动表单，
  保存只提交与加载时不同的字段（core `todo_form::changes`）——新的编辑类窗口也按这个做，不要整表提交；打开方是清单 / 日历窗口的子窗口关闭后
  `WindowManager` 自动 `reload_todos`，设置窗口关闭后再重读设置并 `auto_sync::start`。新增后台刷新路径要遵守同样的规则。
- 清单 / 日历窗口登记为 `WindowKind::List` / `WindowKind::Calendar`，key = core 窗口属性表的 key（`list:<id>` / `calendar`）；按 key 找用
  `WindowManager::block_window(cx, key)`（含原生隐藏着的），默认清单窗口 `default_list(cx)`。托盘「添加待办项」/「打开设置」、应用菜单「设置…」、
  `DebugOpen` 的 toast / confirm 以默认清单窗口为打开方。
- **整个应用的提示**（自动同步失败、加载待办失败、导入成功、托盘新建清单失败）走 `services::notice::{show, show_from, show_topic}`，不要写死
  默认清单窗口（它可能被隐藏）：只在看得见的清单 / 日历窗口里挑（`window_mode::is_shown`；当前激活的 → 发起操作的 → 最近激活过的 → 默认清单 →
  其它按 key），都看不见时先存着、下次有窗口被激活时补显示。窗口自己的操作结果（标题栏同步、改名、删除清单、行操作）仍显示在那个窗口里。
- 清单 / 日历窗口的开关（同步来的新清单开窗、删除的关窗）由 `services::block_windows` 观察 `AppState::lists_revision` 统一对账，窗口自己不处理。
- 新窗口种类：`WindowKind` + 窗口模块的 `open()`（走 `WindowManager::open_child`）；需要截图时在 `windows/mod.rs` 的
  `DebugOpen` / `parse_debug_open` / `open_debug` 加一项并更新 `pc-gpui/scripts/README.md`。

### 2.9.1 未保存的修改：只有一个检查处

- 会弄丢用户输入的窗口（现在是编辑、子任务）实现 `windows::unsaved::KeepsEdits`，构造视图时 `unsaved::guard(window, cx)` 登记一次；新加这类窗口
  照做，系统关闭请求（Alt+F4 / ⌘W）、退出、更新重启、清单被别处删除就都覆盖到了。窗口自己的 X /「取消」/ Esc 一律调 `request_close`，不要直接
  `platform::remove_window`（保存成功后关窗除外）。
- `edits(&self, cx)` 只看不动（清单被删时在后台问，不能打断输入），键入了还没提交的内容（日期 / 时间框、行内改名、放大编辑弹窗的草稿、
  「添加子任务」框）也要算；`settle` 才把失焦提交的内容收进来、收起弹出层，只在用户要关窗 / 退出时调用。
- 正在保存（`Edits::Saving`）时不关窗；退出先等它存完（最多 3 秒，超时当作没保存）。保存成功到窗口真的关掉之前不要把"正在保存"复位。
- 会结束进程的用户操作走 `unsaved::request_quit` / `unsaved::confirm_leave`，不要直接 `db::quit_after_pending` / `cx.quit()`。确认框弹在最上面那个
  子窗口里（被遮罩的窗口操作不了），同一时刻只问一次。GPUI 在 macOS 上没有实现 `applicationShouldTerminate:`，程序坞右键「退出」与
  别的程序发来的退出请求拦不住。
- 窗口马上要关时，要让用户看到的提示用 `services::notice::show`（显示在清单 / 日历窗口里），不要在快关掉的窗口里 `message::success`。

### 2.10 键盘

- 键绑定的 action 先于 `on_key_down` 派发。编辑类窗口的 Esc / Ctrl+Enter 是 action（`util::editor_shortcuts`，key context
  `MiniTodoEditor`）：弹层打开时由窗口自己的处理函数先收起弹层（`any_popup_open` / `close_popups`）。
- 多行编辑器的 Enter 插入换行且不冒泡：`MiniTodoEditor > Input` 上下文额外绑定了 Ctrl+Enter 抢在换行之前。
- `App::bind_keys` **不去重**：全局按键绑定只注册一次（`util::editor_shortcuts::init` 用 Global 标记守卫），不要在每次开窗时注册。
- 带 key context 的绑定只在**焦点在该元素树里**时派发：窗口里没有焦点（或焦点所在的元素这一帧没渲染，比如改名结束、输入框卸载了）时
  派发路径只有窗口的根节点，绑定不生效。清单窗口的 Ctrl+N / ⌘N（`NewTodo`，key context `MiniTodoList`，绑定 `secondary-n`）因此在根元素
  `track_focus`：建窗时聚焦根元素，窗口激活时焦点不在树里（`FocusHandle::contains_focused` 为假）就交回根元素，改名结束也交回。
  `track_focus` 的元素在任意左键按下冒泡到它时都会拿走焦点（子元素先聚焦了就 `prevent_default` 不抢），改名输入框因此在点窗口别处时失焦提交。

### 2.10.1 双击空白处

- 双击在**按下**时判定（`MouseDownEvent.click_count >= 2`），不用 `on_click`（不给容器记下按下，不触发 §2.5.2 的悬停问题）。
  容器（清单窗口的内容区 / 象限、日历日格）挂 `on_mouse_down(Left)` 判断双击，处理了就 `stop_propagation`（外层容器与下面的缩放手柄不再收到）；
  "不算空白"的子元素（待办行、日历待办条、FAB）对 `click_count >= 2` 的按下 `stop_propagation`——冒泡阶段子元素 / 后绘制的兄弟元素先执行，
  同一元素里 `on_click` 的按下记录比 `on_mouse_down` 后注册、先执行，所以它们自己的单击照常。日历的待办条与日格是兄弟元素（绝对定位叠在网格上、
  不 `occlude`），两者的 hitbox 都算悬停，靠条后绘制先收到事件拦下。

### 2.11 debug 专用开关只在 debug 构建生效

- 只在 `cfg(debug_assertions)` 下读取，release 一律忽略（Windows e2e 的 P01 在 release 套件里验证忽略 `MINI_TODO_DATA_DIR` /
  `MINI_TODO_DEBUG_OPEN`）：

| 变量 | 作用 |
|---|---|
| `MINI_TODO_DATA_DIR` | 数据目录（库 / 图片 / 备份 / 图标缓存）、日志 `<dir>/logs`；**不启用单实例、不刷新开机自启项**、不自动弹更新日志也不写本机版本记录。与安装版并存实测时必须带上 |
| `MINI_TODO_FENCES_ROOT` | 收纳根目录（代替 `%USERPROFILE%\MiniTodo收纳箱`；macOS `~/MiniTodo收纳箱`） |
| `MINI_TODO_SCREEN_ID_FILE` | 文件内容非空时替代屏幕组合 ID |
| `MINI_TODO_DEBUG_OPEN` | 加载完数据后额外打开的窗口（截图 / e2e 用，格式见 `pc-gpui/scripts/README.md`）；这些窗口不走模态关系 |
| `MINI_TODO_DEBUG_CHANGELOG` | `auto`：数据隔离下也按正常规则判定启动时是否弹出更新日志、写 settings `last_run_version`（`services::changelog`；默认隔离时既不弹也不写，e2e / regress 先 seed 再启动不会被弹窗打乱） |
| `MINI_TODO_DEBUG_LATEST_VERSION` | 版本检查不联网，直接当作最新版本 |
| `MINI_TODO_DEBUG_DIALOG_PATH` | 导出 / 导入的文件对话框不弹出，直接返回该路径 |
| `MINI_TODO_DEBUG_WINDOWS_UI` | `1` 时 Linux / macOS 上也显示 Windows 专有的设置项 |
| `MINI_TODO_DEBUG_FENCE_STATE` | `onedrive` / `drag-hover`：收纳箱直接显示云同步提示（OneDrive / macOS iCloud 文案）/ 拖入悬停框 |
| `MINI_TODO_DESKTOP_DIR` | 代替"用户桌面"（core `fence_fs::user_desktop_dir`：收纳箱移回的兜底目标等）；mac e2e 用它避开真实 `~/Desktop` 的隐私授权框 |

- 前三个与旧版同名同义（core `db::paths`、`services::fence_fs`、`settings::screen_config_id` 读取）。新增 debug 开关同样只在
  `cfg(debug_assertions)` 下读取，并写进 app README §5 与 `pc-gpui/scripts/README.md`。
- 开机自启注册表项（`HKCU\…\Run\mini-todo`；mac 为 `~/Library/LaunchAgents/mini-todo.plist`）与单实例互斥量（mac 为
  `/tmp/com_tauri_app_mini_todo_si.sock`）和旧版 / 安装版共用：隔离运行时绝不刷新 / 切换它们。

### 2.12 平台差异

- 目标平台 Windows 10/11 与 macOS 11+（预览，§2.15）。Linux 只用于 CI 与截图 / e2e：没有托盘、单实例、开机自启、嵌入桌面、收纳箱真实文件操作；
  `platform/fallback.rs` 为 no-op 或用 GPUI 能力近似（Linux 上无法程序化移动窗口）。
- **`cfg(not(windows))` 不等于 Linux**：mac 上它同样成立。只给 Linux 的行为写 `cfg(target_os = "linux")`（如"最后一个窗口关闭即退出"），
  Windows + mac 共有的写 `cfg(any(windows, target_os = "macos"))`（托盘、单实例），Linux 的空实现写 `cfg(not(any(windows, target_os = "macos")))`。
- `QuitMode::Explicit`：Windows 上关掉所有窗口进程不退出（托盘常驻）；macOS 同样不退出（菜单栏图标常驻，Dock / 菜单栏图标再唤起，⌘Q 退出）；
  Linux 没有托盘，最后一个窗口关闭时退出（`lib.rs` 的 `cfg(target_os = "linux")`）。
- Windows 专有设置项按 `cfg!(windows)` 显示（`MINI_TODO_DEBUG_WINDOWS_UI=1` 可在 Linux / mac 上显示以对照参考截图）；mac 专有提示按
  `cfg!(target_os = "macos")`（如设置页"WebDAV 密码以明文保存"）。
- 所有 `cfg(windows)` 代码必须通过 `x86_64-pc-windows-gnu` 交叉 clippy（见 [verification.md](./verification.md) §3）；mac 代码见
  [verification.md](./verification.md) §7（`mac-check` 交叉检查 + CI 的 macOS 作业）。

### 2.13 文本排版与已知视觉偏差

- **中文避头尾**：GPUI 的换行器（`gpui-pre/src/text_system/line_wrapper.rs`）在任意 CJK 字符间断行，但不做避头尾——全角标点
  （`，。、；：！？）」`）可能落到行首，折行位置与浏览器可能差一个字。不要为了逐像素一致去改换行器；确有需要时：
  CSS `word-break: break-all` 用 `windows/fence/grid.rs` 的 `break_all`（字符间插零宽空格），按空格折行用
  `list_window/todo_item.rs` 的 `wrapping_words`。
- GPUI 没有文字阴影（收纳箱文件名用错位重绘近似）、线性渐变只有两个色标（取色器色相条分段拼接）、位图不支持变换
  （图片预览旋转在后台用 `image` crate 处理）、自带删除线对中文落在基线附近（`todo_item::strike` 自绘）。
- 滚轮增量方向与 DOM `deltaY` 相反（向上为正）。
- Markdown 编辑是"源码 + 预览"（旧版 Milkdown 所见即所得无法 1:1 还原，PRD D7）；只读渲染、图片、链接白名单与旧版一致。
  与文字同段的图片拆成"文字段 / 图片 / 文字段"排在同一行（放不下换行），文字段是一整块：长到一行放不下时独占一行，
  不像旧版那样接着图片所在行的剩余宽度排。

### 2.14 布局易错点（taffy）

- 百分比高度 / 最小高度（`h_full`、`min_h_full`）只在父元素高度**确定**时生效；父元素只有 `min_h` / `max_h`（如描述框）时按 auto 处理，
  元素缩成内容高度。要"至少撑满父元素、内容更多时随内容增高"：父元素 `flex().flex_col()`，子元素 `flex_grow(1.).flex_shrink_0()`
  （`ui::markdown_editor` 的根元素；缺陷 D1：空描述框只有顶部 10px 能点进编辑）。
- `overflow_y_scroll` 的可滚动范围只按**直接子元素**的边界计算（gpui `Div::prepaint`）：滚动容器的直接子元素不要 `size_full`
  （高度被钉成容器高度，孙元素溢出也滚不动），用 `min_h_full`（子任务内容框）。

### 2.15 macOS（AppKit；gpui-pre-macos 0.3.9）

gpui-pre-macos 能建窗（位置 / 显示器 / 置顶层级 / 可缩放都只在建窗时给）、拖动（`start_window_move`）、缩放（`zoom_window`）、激活，
但**没有**运行时摆窗、改层级、显示 / 隐藏单个窗口、改 style mask；这些在 `platform/macos/ns.rs` 里用 objc2 直接调 NSWindow / NSScreen / NSEvent。
维护者没有 Mac，下面每条都是"不遵守就出错"且只能靠 CI 的 macOS runner 发现的：

- **AppKit 调用只在主线程**：AppKit 对象都是 `MainThreadOnly`；`ns.rs` 每个函数先 `MainThreadMarker::new()`，不在主线程就返回 `None` / `false`
  并只警告一次。GPUI 在 mac 上的前台（事件处理、`cx.spawn` 的前台任务）就是主线程，后台线程（`background_executor`、`spawn_db`、
  `std::thread`）里不要碰 `platform::*`。同理：`UNUserNotificationCenter`（`cx.show_system_notification`）只能在主线程，调度器经通道交给前台
  （`services/scheduler.rs`）；tray-icon / muda 必须在主线程、run loop 已运行后创建——`services::tray::start` 放在 `Application::run` 的回调里
  （GPUI 在 `applicationDidFinishLaunching:` 里执行它）。tray-icon 的菜单 / 点击回调也在主线程，但照样只投 channel，不碰 `App`。
- **`Hwnd` 在 mac 上是 NSWindow 的窗口号（`windowNumber`），不是对象指针**：每次调用都在 `NSApp.windows` 里按窗口号重新找，找不到就当窗口已关、
  什么都不做。不要保存、解引用 NSWindow / NSView 指针：GPUI 关窗后对象可能已释放，地址还可能被新窗口复用。`platform::hwnd(window)` 只在
  持有 `&Window` 的那一刻从 `raw_window_handle` 的 `ns_view` 取窗口号。
- **写操作同样要延后**：`setFrame:` / `setFrameOrigin:` / `orderOut:` / 改 style mask 会同步触发 GPUI 的 `windowDidMove:` / `windowDidResize:`
  等回调，App 被借用时 GPUI 处理不了——与 Win32 一样遵守 §2.2（`&Window` 版本已自动延后；`Hwnd` 原始调用只在 `cx.spawn` 里、`update` 之外）。
  菜单动作在活动窗口的 `update` 里派发（窗口正被借用），碰窗口的处理一律 `cx.defer` 到派发之后（`services/mac_menu.rs` 的 `with_active_window`）。
  读操作（frame、`NSScreen.screens`、`NSEvent.mouseLocation`）与 `ns::prepare_new_window` 不触发回调，随时可调。
- **坐标**（`platform/mac_geometry.rs` 模块文档）：AppKit 是全局点、主屏左下原点、y 向上；GPUI 的逻辑像素 = 点，但窗口 `bounds()` 与建窗的
  `window_bounds` 都是**所在显示器本地**的（以该屏左上角为原点）；`cx.displays()` 的 `bounds()` 原点恒为 (0, 0)。因此：
  - `WindowSpec.bounds` 一律写全局逻辑坐标，由 `windows::open_window` 经 `platform::creation_bounds` 换成显示器本地坐标并补上目标显示器；
    不要绕过 `open_window` 直接 `cx.open_window`，也不要用 `cx.displays()` 排多屏布局（用 `platform::monitors`）
  - 本 crate 的"物理像素" = 全局点坐标（左上原点）× **统一系数**（所有屏 `backingScaleFactor` 的最大值）；逻辑 → 物理用
    `platform::physical_scale(window)`，**不要**用 `window.scale_factor()`（那是窗口所在屏自己的缩放，混合缩放时与统一系数不同）。
    `MonitorInfo.scale` 在 mac 上恒为统一系数
  - 屏幕组合 ID 例外：分辨率与缩放按各屏自己的缩放算、多屏相对排布按统一系数的左上原点坐标系算（`platform::screen_monitors` → `mac_geometry::ScreenLayout::screen_monitors`），单屏与 2.5.0 逐字一致
  - 窗口 frame = 客户区（`FullSizeContentView`），没有 Windows 那样的不可见边框；换算逻辑放 `mac_geometry.rs`（全平台编译，Linux 上跑单测）
- **红绿灯**：所有窗口都带 `TitlebarOptions { appears_transparent: true }`，AppKit 会在左上角画系统的关闭 / 最小化 / 缩放按钮，压在自绘标题栏上。
  `windows::open_window` 建窗后**立即**（不延后，不触发回调）`Hwnd::prepare_after_open` 隐藏它们，并关掉 NSPanel（`PopUp` / `Floating` 窗口）的
  `hidesOnDeactivate`、对本该显示的窗口补一次显示。**改 style mask 后 AppKit 可能重建标题栏、红绿灯重新出现，还会换掉第一响应者**（键盘输入
  不再进 GPUI 视图）：所有改 mask 的代码都走 `ns.rs` 的 `update_style`（改完重新隐藏按钮、把第一响应者还回去），不要直接 `setStyleMask`。
- **`app_owns_titlebar_drag: true`**（`WindowSpec::options()`，只对 mac 生效）不要去掉：否则 AppKit 从顶部那条标题栏区域拖窗、为区分双击而
  延迟标题栏上的点击。编辑等窗口拖窗走 `start_window_move`（`ui::title_bar::drag_region` 的非 Windows 分支，必须在鼠标按下 / 移动的事件处理里同步调用）；
  清单 / 日历窗口与收纳箱都是自绘拖动（§2.3），不走它。GPUI mac 在左键按住时每 16ms 重放上一次 mouseDragged（`synthetic_drag`，位置与修饰键都是旧的）：
  自绘拖动按全局光标重算位置，重放是无副作用的重复。
- **激活**：点菜单栏图标 / 菜单项、单实例转交、Dock 唤起时本应用多半不在前台，新开或唤起的窗口会落在前台应用的窗口之后——先 `cx.activate(true)`
  （`tray::activate_app`、`window_mode::bring_all_to_front` / `bring_to_front` / `reset_all`、单实例接收端已处理）。`on_reopen` 只在没有可见窗口时回调：
  移到屏幕边缘（贴边隐藏）的窗口仍算可见，这类状态要在窗口自己的激活回调里处理（清单 / 日历窗口的 `window_mode::on_activated(key)`）；同理，有清单 /
  日历窗口显示着时点 Dock 不会带出隐藏的清单窗口（已知限制，只能用菜单栏图标左键）。
- **AppKit 会约束窗口位置**：带标题栏样式的窗口顶边不能高过菜单栏，`setFrameOrigin:` 可能没到目标位置。依赖"窗口真的到了那里"的逻辑
  （贴边隐藏）要读回实际 frame 判断（mac 的 `Hwnd::set_client_position` 已据实返回成败），不要假设摆窗必然成功。
- **应用菜单与退出**：GPUI 不会自动建主菜单，没有 `set_menus` 就没有 ⌘Q，系统文件面板里的 ⌘C / ⌘V 也不工作（AppKit 靠菜单项的 key equivalent
  派发）。`services::mac_menu::init` 在 `theme::init` 之后调用一次，**快捷键要先于 `set_menus` 绑定**（菜单项才显示快捷键）；编辑菜单的动作就是
  gpui-base 输入框的 `input::*`，快捷键沿用输入框自己的绑定，不重复绑定。关窗口不退出（`QuitMode::Explicit`），`on_reopen` 只在没有可见窗口时回调。
- **激活策略**：GPUI 在 `applicationDidFinishLaunching:` 里按自身状态重设激活策略（默认 Regular），Info.plist 的 `LSUIElement` 会被覆盖；
  要隐藏 Dock 图标只能用 `cx.set_activation_policy(Accessory)`（或建 `Application` 时 `with_windowing(Headless)`），目前不做。
- **字体**：GPUI 只在**主字体族**上把 `.SystemUIFont` 换成系统界面字体 `.AppleSystemUIFont`；回退列表原样交给 CoreText，写 `.SystemUIFont`
  等于没写——回退项要写真实族名 `.AppleSystemUIFont`（`theme::font_family_as_fallback`，`todo_font` 用它）。字体下拉用
  `cx.text_system().all_font_names()`，去掉 `.` 开头的私有字体。Linux 的替身字体（Liberation / Noto）mac 上没有，新增字体 token 时三个平台都要给值。
- **文件对话框**用 GPUI 的 `prompt_for_paths` / `prompt_for_new_path`（原生面板、非模态，没有过滤器与标题）。不要在 mac 上用 rfd 的同步接口：
  它把面板同步派到主队列 `runModal`，对话框期间 GPUI 的前台任务全部停摆。要过滤器时用 rfd 的 async + `set_parent`（sheet）。
- **系统通知**只在从 `.app` 启动时可用（GPUI 没有 bundle id 时只记一条日志，避免系统 abort），且 bundle 至少要 ad-hoc 签名；拿不到投递结果。
  e2e / 本地调试要先 `scripts/macos/bundle.sh <二进制> - <目录>` 包成 `.app`。
- **代码分层**（这样 Linux / Windows 上也能检查大部分 mac 代码）：
  - objc2 的 AppKit 调用写进**不依赖 GPUI 与本 crate 其它模块**的文件（`platform/macos/ns.rs`；同类的还有 `services/autostart.rs`、
    `services/single_instance/unix_socket.rs`、`services/tray/mac_icon.rs`，以及 core 的收纳箱文件层 `services/fence_fs/mac.rs`——core 整体依赖
    bundled SQLite，只能在 Mac 上编译，所以 `mac.rs` 必须是不 `use super::` / `crate::` 的叶子模块，同一份源码按 edition 2021 / 2024 都能编译），
    并在 `scripts/mac-check/src/lib.rs` 里加一行 `#[path]` 模块；改 app / core 的 mac 依赖版本 / 特性时同步改 `scripts/mac-check/Cargo.toml`
    （特性 = 两者的并集，逐项一致）
  - 纯换算 / 纯逻辑写成全平台编译带单测（`mac_geometry.rs`；`mac_menu.rs` 全平台编译、只在 mac 上调用，Linux clippy 能检查它对 GPUI API 的用法），
    用 `#[cfg_attr(not(target_os = "macos"), allow(dead_code))]` 压住非 mac 的未使用警告
  - `platform/macos/mod.rs` 等 GPUI 胶水尽量薄——它只有 CI 的 macOS 作业能编译（[verification.md](./verification.md) §7）
- **测试里的临时目录**：mac 的临时目录 `/var/folders/…` 是 `/private/var/folders/…` 的符号链接，SQLite（库路径）与 FSEvents（`notify`）报告的是
  解析后的路径。比较路径前两边都 `canonicalize`（`db/backup.rs` 的测试），或只在 mac 上 `canonicalize`（Windows 上 `canonicalize` 会变成 `\\?\` 路径，
  反而对不上）。收纳箱的生产代码也要处理（访达拖放给的同样是解析后的路径）：mac 上 `fence_fs::fence_root_dir`、`watch_root_at` 与
  `MINI_TODO_DESKTOP_DIR` 的覆盖目录都先 `canonicalize`（真实 `~/Desktop` 不碰，它受隐私保护）。
- **收纳箱窗口（桌面层的不激活面板）**：mac 上收纳箱建成 `WindowKind::PopUp`（NSPanel + `NonactivatingPanel`，只能建窗时给）、`show: false`，
  建窗后在 `cx.spawn` 里 `Hwnd::make_desktop_layer`（层级 `CGWindowLevelForKey(kCGDesktopIconWindowLevelKey) + 1`、collectionBehavior
  **整体替换**成 `CanJoinAllSpaces | Stationary | IgnoresCycle | FullScreenNone`、`canHide = NO` 等）再 `orderFrontRegardless`。GPUI 建窗后不再改层级，
  本 crate 里会改的只有 `ns::set_floating`（`set_topmost`）——**收纳箱窗口绝不能调它**，也不调 `setFloatingPanel:` / `bring_to_front`。
  单击、拖动、拖入、打开项目都不激活应用；非激活面板单击不一定成为 key 窗口，所以只有要键盘的改名激活应用：先 `cx.activate(true)` 再
  `window.activate_window()`，并在宽限期内复查、把 key 从清单窗口拿回来（激活应用时 AppKit 会把 key 还给上次的 key 窗口；宽限期内的失去 key /
  输入框 Blur 不当作提交，宽限期结束仍不是 key 才提交，`windows/fence/mod.rs` 的 `begin_mac_rename_focus`）。菜单动作（⌘M / ⌘W）对收纳箱跳过。
  契约见 [backend/desktop-fences.md](../backend/desktop-fences.md)「场景：macOS 上的收纳箱」。
- **系统取色面板**（`fence_win::choose_color` 的 mac 实现，`ns::show_color_panel` / `color_panel_state`）：`NSColorPanel` 是 `MainThreadOnly` 的共享
  非模态面板，只能在前台任务里碰；要 `setHidesOnDeactivate(false)`（NSPanel 默认失活就藏，会被轮询误判成"关掉了"）；读分量前先
  `colorUsingColorSpace(sRGB)` 并确认 RGB 模型——对非 RGB 颜色读 `redComponent` 抛 ObjC 异常，穿过 Rust 帧直接 abort。
  显示它会激活应用并让当前 key 窗口失去 key（触发 GPUI 回调），所以放在任务里、不在事件处理（App 被借用）里直接做。
- Windows 专有的 `platform::*` 在 mac 上是 no-op：`set_tool_window`（程序坞 / ⌘Tab 是整个应用的）、`set_owner`（mac 子窗口会跟着父窗口移动，语义不同；
  模态只靠遮罩与 `forward_activation`）、`set_round_corners`、`set_system_menu`、`embed::*`（mac 收纳箱走 `Hwnd::make_desktop_layer`）；`ex_style()` 恒 0
  （`window_mode` 的 tool window 自愈只在 Windows 上做）。反过来 `Hwnd::make_desktop_layer` / `describe_layer` 在 Windows / Linux 上是 no-op。

---

## 3. `gpui-kit` 精确钉版本与升级

- `crates/app/Cargo.toml`：`gpui-kit = "=0.7.3"`（**精确**版本）。gpui-pre 是 Zed 的每周快照，次版本之间就有不兼容的 API 变化；
  不要改成 `^`，也不要单独升级 gpui-pre / gpui-component（由 gpui-kit 统一 re-export）。
- `windows` crate：app 用 0.62（与 gpui-pre-windows 同一版本，避免再编一份）；core 用 0.58（沿用旧 Tauri 版代码时的版本，与 app 独立；
  要统一须单独立项，并跑 core 的 Windows 专属测试与 Windows e2e）。
  app 缺 feature 时追加到列表末尾。
- `Cargo.lock` 提交；CI 一律 `--locked`。

升级步骤（每一步都要做，任何一项行为变了就改实现并更新本文件与 app README）：

1. 读新版本源码，逐项核对本项目依赖的行为：`start_window_move` 在 Windows 上是否仍为空操作；`GWLP_USERDATA` 占用；是否开始处理
   `WM_WINDOWPOSCHANGING` / 改写 ex style；`WindowControlArea::Drag` → `HTCAPTION`；缩放热区是否仍按建窗时的 `is_resizable`；
   `WindowKind::PopUp` 的样式映射；`calculate_window_rect` 的边框对半分（客户区偏高）与 `WM_NCCALCSIZE` 只去顶边是否还在
   （`windows::open_window` 的客户区校正、`platform::FrameInsets` 的单测依赖它）；建窗样式是否仍带 `WS_SYSMENU`、运行期是否开始
   改写 `GWL_STYLE`（`open_window` 建窗后去掉 `WS_SYSMENU` 依赖它）；文件拖放是否仍不改输入模态、`on_drop` 是否仍要求
   `is_hovered`（`ui::external_drop` 依赖它）；自绘拖动（§2.3，收纳箱移动 / 缩放）依赖的：Windows 鼠标按下时 `SetCapture`、`on_drag_move`
   是捕获阶段且不看悬停、`on_drag` 的 2px 阈值与开始后抑制 click、拖动期间 `on_hover` 报 `false`、`active_drag` 只在 MouseUp 后清掉、
   `MouseDownEvent.click_count`（收纳箱双击改名、清单 / 日历窗口双击空白新建，§2.10.1）、没有焦点时按键只派发到根节点（§2.10）；Markdown 图片手柄依赖的：`active_drag` 在 MouseUp 派发完才清掉（编辑器根元素
   用 `has_active_drag` 区分拖动结束的松手）、`DragMoveEvent.bounds` 是注册监听的元素的 hitbox（图片框的实际大小）、`on_click` 里
   `stop_propagation` 能拦下父元素的 `on_mouse_up`；gpui-pre-windows 的 `read_from_clipboard` 是否仍只取第一个图片格式、不认 MIME 名
   格式（`platform::clipboard` 存在的理由；修好了可以删掉它改回 GPUI 的结果）；`on_hover` 是否仍在元素记着按下时报 `false`、鼠标监听是否仍在 Bubble 阶段倒序派发
   （§2.5.2，清单窗口待办行的操作条依赖它）；透明窗口（DirectComposition）实现；`QuitMode` 默认值；`Root` / `RootPlugin` 接口
   （`UiLayer` 依赖）；`gpui_kit::base::TextView::markdown(..).image_source(..)`；`img(&str)` 的 URI 判定；换行器规则；
   Windows release 构建的 `fxc.exe` 着色器预编译（`gpui-pre-windows/build.rs`）。
   macOS（§2.15，gpui-pre-macos / gpui-pre-apple）：gpui-kit 是否仍给 `gpui_platform` 开 `font-kit`（漏开时 mac 上退回 `NoopTextSystem`，
   界面一个字都不画——mini-term issue #82）与 `runtime_shaders`（关了就要构建期 `xcrun metal`）——用
   `cargo tree --locked --offline --target aarch64-apple-darwin -e features -i gpui-pre-apple` 核对；窗口 `bounds()` / `window_bounds` 是否仍是
   显示器本地坐标、`displays()` 原点是否仍恒为 0（`creation_bounds`、`mac_geometry` 依赖它）；`TitlebarOptions` 的 style mask 与红绿灯、
   NSPanel 的 `hidesOnDeactivate`；`app_owns_titlebar_drag`；`.SystemUIFont` 别名只认主字体族；`show_system_notification` 的 bundle 守卫与线程要求；
   `did_finish_launching` 是否仍重设激活策略、`on_reopen` 的回调条件；`set_menus` / `MenuItem::os_action`；`setReleasedWhenClosed:NO`。
   收纳箱（desktop-fences.md「场景：macOS 上的收纳箱」）：`PopUp` 是否仍是带 `NonactivatingPanel` 的 NSPanel、层级 / collectionBehavior 是否仍只在
   `MacWindow::open` 里设（运行期不重设）、`PopUp` 是否仍有 `ActiveAlways` 跟踪区；所有窗口是否仍 `registerForDraggedTypes:` 文件类型、外部拖入回报的
   拖放操作；`start_window_move` 是否仍是 `performWindowDragWithEvent:`（编辑等窗口的 `drag_region`）；收纳箱与清单 / 日历窗口的自绘拖动：mouseDragged 是否仍只发给按下的面板、
   `synthetic_drag` 是否仍在松开左键后停止；`acceptsFirstMouse` / `canBecomeKeyWindow`。
2. 对齐 app 的 `windows` crate 版本与 gpui-pre-windows 一致；mac 的 `objc2` / `objc2-foundation` / `objc2-app-kit` 与 gpui-pre-macos 一致
   （同步改 `scripts/mac-check/Cargo.toml`）。
3. 若开启 `gpui-kit/test-support`：旧 lock 会出现 `cocoa` / `unicode-properties` 版本冲突，删掉 lock 重新生成（见 gpui-api.md §C1）。
4. 跑 [verification.md](./verification.md) 的**全部**门槛：Linux fmt / clippy / test、Windows 交叉 clippy、`mac-check`、`regress.py` 全部场景
   （`--before` 指向升级前的输出，逐张对照）与 `--smoke`、Linux e2e、Windows e2e（debug + release 两个 job）、macOS e2e（`checks` / `smoke` /
   `release-smoke`）与 `pc-gpui-ci.yml` 的 macos 作业（universal 构建）。
5. 更新 `research/gpui-api.md` 的结论（或在本文件记录差异）、app README 的版本号与约定。

---

## 4. Wrong vs Correct

### Wrong — 在事件处理里同步调用阻塞的 core 函数

```rust
.on_click(cx.listener(|this, _, _, cx| {
    // 卡住所有窗口（SQLite 加锁 / 磁盘 IO 都在 GPUI 主线程上）
    this.todos = mini_todo_core::todo::list(&Db::get(cx)).unwrap_or_default();
    cx.notify();
}))
```

### Correct — 后台执行，`WeakEntity` 回前台

```rust
fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let task = spawn_db(cx, mini_todo_core::todo::list);
    cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
        let result = task.await;
        let _ = this.update_in(cx, |this, window, cx| match result {   // 窗口已关闭时 Err，忽略
            Ok(todos) => { this.todos = todos; cx.notify(); }
            Err(e) => message::error_with(window, cx, "加载已完成待办失败", &e),
        });
    })
    .detach();
}
```

### Wrong — App 借用期间直接动窗口

```rust
.on_click(cx.listener(|_, _, window, _| {
    if let Some(h) = platform::hwnd(window) {
        h.set_rect(rect);   // 立即 SetWindowPos：GPUI 收到 WM_SIZE 时 App 正被借用，几何变化被丢弃
    }
}))
```

### Correct — 用接收 `&Window` 的版本（自动延后），或在 `cx.spawn` 里、`update` 闭包之外调用原始方法

```rust
.on_click(cx.listener(|_, _, window, cx| {
    platform::set_client_rect_physical(window, cx, rect);   // 延后到下一个前台任务（按客户区）
}))
```

### Wrong — 字面量颜色、本地图片传字符串

```rust
div().text_color(rgb(0x606266)).child(img(path.to_string_lossy().to_string()))
```

### Correct

```rust
div().text_color(theme::ep().text_regular).child(img(path.clone()))   // PathBuf
```
