// [TodoRepository] 的真实实现：一层薄转发到 flutter_rust_bridge 生成的函数（`lib/src/rust/api/*`）。
// 业务逻辑（合并、时间规范化、清单兜底、重复提醒推算、表单 → 请求）全在 Rust / core 里，这里不加任何规则。

import 'dart:typed_data' show Uint8List;

import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart'
    show Int64List;

import '../src/rust/api/calendar.dart' as rust_calendar;
import '../src/rust/api/lists.dart' as rust_lists;
import '../src/rust/api/reminders.dart' as rust_reminders;
import '../src/rust/api/sync.dart' as rust_sync;
import '../src/rust/api/todos.dart' as rust_todos;
import 'repository.dart';

class RustRepository implements TodoRepository {
  RustRepository();

  late final int _defaultListId = rust_lists.defaultListId();

  @override
  Future<Snapshot> loadSnapshot() => rust_todos.loadSnapshot();

  @override
  Future<int> changeSeq() => rust_todos.changeSeq();

  @override
  Future<Todo> getTodo(int id) => rust_todos.getTodo(id: id);

  @override
  Future<CreatedTodo> createTodo(TodoForm form) =>
      rust_todos.createTodo(form: form);

  @override
  Future<Todo> saveTodo(int id, TodoForm form, TodoOriginal original) =>
      rust_todos.saveTodo(id: id, form: form, original: original);

  @override
  Future<Todo> setTodoCompleted(int id, bool completed) =>
      rust_todos.setTodoCompleted(id: id, completed: completed);

  @override
  Future<Todo> setTodoQuadrant(int id, int quadrant, String? color) =>
      rust_todos.setTodoQuadrant(id: id, quadrant: quadrant, color: color);

  @override
  Future<Todo> moveTodoToList(int id, int listId) =>
      rust_todos.moveTodoToList(id: id, listId: listId);

  @override
  Future<void> deleteTodo(int id) => rust_todos.deleteTodo(id: id);

  @override
  Future<void> reorderTodos(List<int> ids) =>
      rust_todos.reorderTodos(ids: Int64List.fromList(ids));

  @override
  Future<SubTask> createSubtask(int parentId, String title, String? content) =>
      rust_todos.createSubtask(
        parentId: parentId,
        title: title,
        content: content,
      );

  @override
  Future<SubTask> updateSubtask(
    int id, {
    String? title,
    String? content,
    bool? completed,
  }) => rust_todos.updateSubtask(
    id: id,
    title: title,
    content: content,
    completed: completed,
  );

  @override
  Future<void> deleteSubtask(int id) => rust_todos.deleteSubtask(id: id);

  @override
  Future<void> reorderSubtasks(List<int> ids) =>
      rust_todos.reorderSubtasks(ids: Int64List.fromList(ids));

  @override
  Future<String> imagesDir() => rust_todos.imagesDir();

  @override
  Future<String> saveImage(Uint8List bytes, String ext) =>
      rust_todos.saveImage(bytes: bytes, ext: ext);

  @override
  int get defaultListId => _defaultListId;

  @override
  Future<TodoList> createList(String name) => rust_lists.createList(name: name);

  @override
  Future<TodoList> renameList(int id, String name) =>
      rust_lists.renameList(id: id, name: name);

  @override
  Future<int> deleteList(int id) => rust_lists.deleteList(id: id);

  @override
  Future<int> listTodoCount(int id) => rust_lists.listTodoCount(id: id);

  @override
  String normalizeListName(String name) =>
      rust_lists.normalizeListName(name: name);

  @override
  Future<String> listViewMode(int listId) =>
      rust_lists.listViewMode(listId: listId);

  @override
  Future<void> setListViewMode(int listId, String mode) =>
      rust_lists.setListViewMode(listId: listId, mode: mode);

  @override
  Future<SyncSettings> getSyncSettings() => rust_sync.getSyncSettings();

  @override
  Future<void> saveSyncSettings(SyncSettings settings) =>
      rust_sync.saveSyncSettings(settings: settings);

  @override
  Future<bool> testWebdavConnection(
    String url,
    String username,
    String? password,
  ) => rust_sync.testWebdavConnection(
    url: url,
    username: username,
    password: password,
  );

  @override
  Future<SyncOutcome> runSync(SyncKind kind) => rust_sync.runSync(kind: kind);

  @override
  List<rust_calendar.LunarDay> lunarDays(String start, int count) =>
      rust_calendar.lunarDays(start: start, count: count);

  @override
  Future<List<HolidayInfo>> fetchHolidays(int year) =>
      rust_calendar.fetchHolidays(year: year);

  @override
  Future<List<int>?> calendarFilter() async =>
      _ids(await rust_calendar.calendarFilter());

  @override
  Future<List<int>?> setCalendarFilter(List<int>? filter) async => _ids(
    await rust_calendar.setCalendarFilter(
      filter: filter == null ? null : Int64List.fromList(filter),
    ),
  );

  @override
  Future<List<UpcomingReminder>> upcomingReminders(int withinDays, int limit) =>
      rust_reminders.upcomingReminders(withinDays: withinDays, limit: limit);

  @override
  Future<List<UpcomingReminder>> settleDueReminders(
    List<ShownReminder> shown,
  ) => rust_reminders.settleDueReminders(shown: shown);

  /// flutter_rust_bridge 的 `Int64List` 元素是 `BigInt`（兼容 Web），清单 id ≤ 2^53−1，转 int 不丢精度
  static List<int>? _ids(Int64List? ids) =>
      ids == null ? null : [for (final id in ids) id.toInt()];
}
