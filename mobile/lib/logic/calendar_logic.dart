// 日历的纯逻辑：月网格（周一开头 42 格）、待办的开始 / 截止日期、跨天条（按行拆段 + 泳道避让）。
// 逐字移植自 PC `windows/calendar_window/logic.rs`（原 `CalendarView.vue`），两边改动要同步。

import '../src/rust/api/models.dart';
import 'datetime.dart';

/// 一个日格
class CalendarCell {
  const CalendarCell(this.date, this.isCurrentMonth, this.isToday);

  final DateTime date;
  final bool isCurrentMonth;

  /// 只对本月格判断
  final bool isToday;
}

bool sameDay(DateTime a, DateTime b) =>
    a.year == b.year && a.month == b.month && a.day == b.day;

/// 按日历日加减（不受夏令时影响）
DateTime addDays(DateTime date, int days) =>
    DateTime(date.year, date.month, date.day + days);

/// 某月的 42 格（周一开头，前补上月尾、后补下月头）；`month` 为 1~12
List<CalendarCell> monthCells(int year, int month, DateTime today) {
  final first = DateTime(year, month, 1);
  final offset = first.weekday - DateTime.monday;
  final start = addDays(first, -offset);
  return List.generate(42, (i) {
    final date = addDays(start, i);
    final current = date.year == year && date.month == month;
    return CalendarCell(date, current, current && sameDay(date, today));
  });
}

/// 上一月 / 下一月
(int, int) shiftMonth(int year, int month, int delta) {
  final index = year * 12 + month - 1 + delta;
  return (index ~/ 12, index % 12 + 1);
}

/// 标题的月份文本 `2026年10月`
String monthText(int year, int month) => '$year年$month月';

/// 节假日要加载的年份：当年；1 月加上一年，12 月加下一年
List<int> holidayYears(int year, int month) => [
  year,
  if (month == 1) year - 1,
  if (month == 12) year + 1,
];

/// 待办在日历上的开始日期：可解析的 `startTime`，否则 `createdAt`
DateTime? todoStartDate(Todo todo) {
  final start = todo.startTime;
  final parsed = (start != null && start.isNotEmpty)
      ? parseLocalDateTime(start, DateTimeKind.start)
      : null;
  final dt = parsed ?? parseLocalDateTime(todo.createdAt, DateTimeKind.start);
  return dt == null ? null : dateOnly(dt);
}

/// 截止日期：可解析的 `endTime`，否则 `null`（调用方按开始日期算）
DateTime? todoEndDate(Todo todo) {
  final end = todo.endTime;
  if (end == null || end.isEmpty) return null;
  final dt = parseLocalDateTime(end, DateTimeKind.end);
  return dt == null ? null : dateOnly(dt);
}

/// 待办是否落在某天（开始 ≤ 那天 ≤ 截止；截止早于开始时只算开始那天）
bool todoCoversDay(Todo todo, DateTime day) {
  final start = todoStartDate(todo);
  if (start == null) return false;
  var end = todoEndDate(todo) ?? start;
  if (end.isBefore(start)) end = start;
  final d = dateOnly(day);
  return !d.isBefore(start) && !d.isAfter(end);
}

/// 某天的待办排序键：开始时间（没有开始时间按创建时间），再按 id
int compareByStart(Todo a, Todo b) {
  DateTime key(Todo t) =>
      parseLocalDateTime(t.startTime, DateTimeKind.start) ??
      parseLocalDateTime(t.createdAt, DateTimeKind.generic) ??
      DateTime(1970);
  final c = key(a).compareTo(key(b));
  return c != 0 ? c : a.id.compareTo(b.id);
}

/// 一行里的一段跨天条
class TodoBar {
  TodoBar({
    required this.todoId,
    required this.row,
    required this.startCol,
    required this.endCol,
    required this.isStart,
    required this.isEnd,
    required this.startKey,
    required this.endKey,
  });

  final int todoId;
  final int row;
  final int startCol;
  final int endCol;

  /// 本段是开始段（只有开始段显示标题）
  final bool isStart;
  final bool isEnd;
  int lane = 0;
  final DateTime startKey;
  final DateTime endKey;
}

/// 计算跨天条（`todoBarsByRow` + `assignLanes`）：按行，行内按开始 / 截止日期排序
List<TodoBar> calendarBars(List<CalendarCell> cells, List<Todo> todos) {
  if (cells.length < 42) return [];
  final first = cells.first.date, last = cells[41].date;
  final rows = List.generate(6, (_) => <TodoBar>[]);
  int? find(DateTime d) {
    final i = cells.indexWhere((c) => sameDay(c.date, d));
    return i < 0 ? null : i;
  }

  for (final todo in todos) {
    final start = todoStartDate(todo);
    if (start == null) continue;
    final end = todoEndDate(todo) ?? start;
    if (end.isBefore(first) || start.isAfter(last)) continue;
    final si = find(start) ?? (start.isBefore(first) ? 0 : null);
    final ei = find(end) ?? (end.isAfter(last) ? 41 : null);
    if (si == null || ei == null) continue;
    final startRow = si ~/ 7, startCol = si % 7;
    final endRow = ei ~/ 7, endCol = ei % 7;
    // 截止早于开始且跨行的不渲染；同行时宽度为负，渲染时跳过
    if (startRow > endRow) continue;
    for (var row = startRow; row <= endRow; row++) {
      rows[row].add(
        TodoBar(
          todoId: todo.id,
          row: row,
          startCol: row == startRow ? startCol : 0,
          endCol: row == endRow ? endCol : 6,
          isStart: row == startRow && !start.isBefore(first),
          isEnd: row == endRow && !end.isAfter(last),
          startKey: start,
          endKey: end,
        ),
      );
    }
  }
  final out = <TodoBar>[];
  for (final bars in rows) {
    _assignLanes(bars);
    out.addAll(bars);
  }
  return out;
}

bool _overlaps(TodoBar a, TodoBar b) =>
    !(a.endCol < b.startCol || b.endCol < a.startCol);

/// 泳道分配：按开始、截止日期排序（稳定），依次取不与已分配段重叠的最小泳道
void _assignLanes(List<TodoBar> bars) {
  final indexed = bars.asMap().entries.toList()
    ..sort((a, b) {
      final c = a.value.startKey.compareTo(b.value.startKey);
      if (c != 0) return c;
      final d = a.value.endKey.compareTo(b.value.endKey);
      return d != 0 ? d : a.key.compareTo(b.key);
    });
  bars
    ..clear()
    ..addAll(indexed.map((e) => e.value));
  final assigned = List<int?>.filled(bars.length, null);
  for (var i = 0; i < bars.length; i++) {
    final used = <int>{
      for (var j = 0; j < bars.length; j++)
        if (j != i && assigned[j] != null && _overlaps(bars[i], bars[j]))
          assigned[j]!,
    };
    var lane = 0;
    while (used.contains(lane)) {
      lane++;
    }
    assigned[i] = lane;
    bars[i].lane = lane;
  }
}

/// 日历上新建的待办的开始时间：那天 00:00（规范存储格式）
String newTodoStartTime(DateTime date) =>
    formatCanonical(DateTime(date.year, date.month, date.day));
