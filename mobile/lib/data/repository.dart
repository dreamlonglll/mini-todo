// 界面与 Rust 绑定之间的一层接口：真实实现 [RustRepository] 调 `lib/src/rust/api/*`，测试用内存里的假实现，
// widget 测试因此不需要 Rust 动态库。数据类直接用生成的 DTO（纯 Dart 类，构造不需要 Rust）。
//
// 约定（与 Rust 侧一致）：
// - 错误是面向用户的中文 `String`，以异常抛出；调用方用 `errorText(前缀, e)` 拼提示
// - 时间一律规范字符串 `YYYY-MM-DD HH:MM:SS`
// - 待办的归属用 [TodoEntry.effectiveListId]（core 算好的有效清单），界面不自己重算

import 'dart:typed_data';

import '../src/rust/api/calendar.dart';
import '../src/rust/api/models.dart';
import '../src/rust/api/reminders.dart';
import '../src/rust/api/sync.dart';
import '../src/rust/api/todos.dart';

export '../src/rust/api/calendar.dart' show LunarDay;
export '../src/rust/api/models.dart';
export '../src/rust/api/reminders.dart' show ShownReminder, UpcomingReminder;
export '../src/rust/api/sync.dart' show SyncKind, SyncOutcome;
export '../src/rust/api/todos.dart'
    show CreatedTodo, Snapshot, TodoEntry, TodoForm, TodoOriginal;

abstract class TodoRepository {
  // ---- 待办 ----

  /// 一次读出 `changeSeq` + 清单 + 待办（core `todo::list` 的顺序：未完成在前、手动排序、新建的在前）
  Future<Snapshot> loadSnapshot();

  /// 本地变更计数；变了才需要重新 [loadSnapshot]
  Future<int> changeSeq();

  Future<Todo> getTodo(int id);

  /// 新建（开了重复提醒时 Rust 再补一次更新；`repeatError` 非空 = 待办已建好、重复提醒没保存）
  Future<CreatedTodo> createTodo(TodoForm form);

  /// 保存编辑：`original` 原样传加载时的值（提醒 / 清单改没改在 Rust 里判断）
  Future<Todo> saveTodo(int id, TodoForm form, TodoOriginal original);

  Future<Todo> setTodoCompleted(int id, bool completed);

  /// 改象限；`color` 给出时同时改颜色
  Future<Todo> setTodoQuadrant(int id, int quadrant, String? color);

  Future<Todo> moveTodoToList(int id, int listId);

  Future<void> deleteTodo(int id);

  /// 手动排序：下标即 `sortOrder`
  Future<void> reorderTodos(List<int> ids);

  // ---- 子任务 ----

  Future<SubTask> createSubtask(int parentId, String title, String? content);

  /// 只改给出的字段
  Future<SubTask> updateSubtask(
    int id, {
    String? title,
    String? content,
    bool? completed,
  });

  Future<void> deleteSubtask(int id);

  Future<void> reorderSubtasks(List<int> ids);

  // ---- 图片 ----

  /// 本机图片目录（`minitodo-image://<文件名>` 映射到这里）
  Future<String> imagesDir();

  /// 保存一张图片，返回后端生成的文件名
  Future<String> saveImage(Uint8List bytes, String ext);

  // ---- 清单 ----

  int get defaultListId;

  Future<TodoList> createList(String name);

  Future<TodoList> renameList(int id, String name);

  /// 删除清单（其下待办移到默认清单），返回移动的待办数
  Future<int> deleteList(int id);

  /// 存储归属是这个清单的待办数（删除确认用）
  Future<int> listTodoCount(int id);

  /// 输入框预校验：返回规范化后的名称，不合法时抛出提示文字（不查重名）
  String normalizeListName(String name);

  /// 清单的视图：`list` / `quadrant`（设备本地）
  Future<String> listViewMode(int listId);

  Future<void> setListViewMode(int listId, String mode);

  // ---- 同步 ----

  Future<SyncSettings> getSyncSettings();

  Future<void> saveSyncSettings(SyncSettings settings);

  /// 测试连接；`password` 为空时用已保存的密码
  Future<bool> testWebdavConnection(
    String url,
    String username,
    String? password,
  );

  Future<SyncOutcome> runSync(SyncKind kind);

  // ---- 日历 ----

  /// 从 `start`（`YYYY-MM-DD`）起连续 `count` 天的农历信息
  List<LunarDay> lunarDays(String start, int count);

  /// 某年的法定节假日与调休
  Future<List<HolidayInfo>> fetchHolidays(int year);

  /// 日历的清单筛选（`null` = 全部清单；设备本地，不同步）
  Future<List<int>?> calendarFilter();

  /// 保存日历筛选，返回实际保存的值（去掉不存在的清单、去重升序；为空时回到 `null`）
  Future<List<int>?> setCalendarFilter(List<int>? filter);

  // ---- 提醒（规则全在 core `reminder`）----

  /// 接下来 `withinDays` 天内要弹的提醒：core 算好的触发时刻（提醒时间 − 提前量；重复提醒往后推若干次），
  /// 按时间排序，最多 `limit` 条。纯读取
  Future<List<UpcomingReminder>> upcomingReminders(int withinDays, int limit);

  /// 结算已到期的提醒（core `run_due`，写库）：`shown` = 系统已经弹过的 (待办, 触发时刻)，静默推进；
  /// 其余到期的推进后返回，由调用方立即补弹
  Future<List<UpcomingReminder>> settleDueReminders(List<ShownReminder> shown);
}
