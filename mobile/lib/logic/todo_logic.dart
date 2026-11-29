// 待办相关的纯逻辑（无 Flutter）：象限与颜色、重复 / 提醒文案、清单名、日历筛选、同步结果文案。
// 规则与文案移植自 PC（`windows/list_window/logic.rs`、`windows/editor/{mod,view,save}.rs`、
// `windows/list_window/name.rs`、`windows/calendar_window/{logic,filter}.rs`、`services/sync.rs`、`state.rs`），
// 两边改动要同步。归属（有效清单）不在这里算：一律用 Rust 给的 `effectiveListId`。

import '../src/rust/api/models.dart';
import 'datetime.dart';

/// 默认清单 id（core `DEFAULT_LIST_ID`；运行时以 Rust 的 `defaultListId()` 为准，这里只给纯逻辑与测试用）
const int kDefaultListId = 1;

/// 默认清单在迁移种子里的名字（找不到默认清单时显示）
const String kDefaultListName = '待办清单';

/// 新建待办的默认颜色（PC `DEFAULT_TODO_COLOR`）
const String kDefaultTodoColor = '#10B981';

/// 新清单的默认名称前缀（PC `NEW_LIST_NAME`）
const String kNewListName = '清单';

/// 象限
class QuadrantInfo {
  const QuadrantInfo(this.id, this.name, this.hex, this.argb);

  final int id;
  final String name;

  /// `#RRGGBB`
  final String hex;

  /// 0xAARRGGBB
  final int argb;
}

/// 四个象限（顺序即网格顺序）
const List<QuadrantInfo> kQuadrants = [
  QuadrantInfo(1, '重要且紧急', '#EF4444', 0xFFEF4444),
  QuadrantInfo(2, '重要不紧急', '#F59E0B', 0xFFF59E0B),
  QuadrantInfo(3, '紧急不重要', '#3B82F6', 0xFF3B82F6),
  QuadrantInfo(4, '不紧急不重要', '#10B981', 0xFF10B981),
];

/// 预设色（名称、`#RRGGBB`；顺序即显示顺序）
const List<(String, String)> kPresetColors = [
  ('红色', '#EF4444'),
  ('橙色', '#F59E0B'),
  ('黄色', '#EAB308'),
  ('绿色', '#10B981'),
  ('青色', '#06B6D4'),
  ('蓝色', '#3B82F6'),
  ('紫色', '#8B5CF6'),
  ('粉色', '#EC4899'),
];

/// 优先级（由颜色派生，同 cloud `priority`：高 #EF4444 / 中 #F59E0B / 低 #10B981，其它颜色没有优先级）
String? priorityOfColor(String color) {
  if (isSameColor(color, '#EF4444')) return '高';
  if (isSameColor(color, '#F59E0B')) return '中';
  if (isSameColor(color, '#10B981')) return '低';
  return null;
}

/// 提前提醒选项（`-1` = 自定义）
const List<(int, String)> kNotifyBeforeOptions = [
  (0, '准时'),
  (5, '5 分钟前'),
  (15, '15 分钟前'),
  (30, '30 分钟前'),
  (60, '1 小时前'),
  (-1, '自定义'),
];

/// 星期（周一 = 1 … 周日 = 7）
const List<(int, String)> kWeekdays = [
  (1, '周一'),
  (2, '周二'),
  (3, '周三'),
  (4, '周四'),
  (5, '周五'),
  (6, '周六'),
  (7, '周日'),
];

/// 重复方式
enum RepeatType {
  daily('daily', '每天', '天'),
  weekly('weekly', '每周', '周'),
  monthly('monthly', '每月', '月');

  const RepeatType(this.value, this.label, this.unit);

  final String value;
  final String label;
  final String unit;

  static RepeatType? parse(String? value) {
    for (final t in RepeatType.values) {
      if (t.value == value) return t;
    }
    return null;
  }
}

/// 颜色相等（去首尾空白、不区分大小写）
bool isSameColor(String a, String b) =>
    a.trim().toLowerCase() == b.trim().toLowerCase();

/// 解析 `#RGB` / `#RRGGBB` 为 0xFFRRGGBB；非法返回 `null`
int? parseHexColor(String color) {
  var s = color.trim();
  if (s.startsWith('#')) s = s.substring(1);
  if (s.isEmpty || !RegExp(r'^[0-9a-fA-F]+$').hasMatch(s)) return null;
  if (s.length == 3) {
    s = s.split('').map((c) => '$c$c').join();
  }
  if (s.length != 6) return null;
  return 0xFF000000 | int.parse(s, radix: 16);
}

/// 象限默认色（非法象限按默认色）
String quadrantColor(int quadrant) {
  for (final q in kQuadrants) {
    if (q.id == quadrant) return q.hex;
  }
  return kDefaultTodoColor;
}

/// 象限信息（非法象限归 1）
QuadrantInfo quadrantInfo(int quadrant) => kQuadrants[quadrantIndex(quadrant)];

/// 非法象限归 1，返回下标 0..3
int quadrantIndex(int quadrant) =>
    quadrant >= 1 && quadrant <= 4 ? quadrant - 1 : 0;

/// 换象限时的颜色（`resolveQuadrantColor`）：颜色还是旧象限的默认色（用户没改过）时跟随新象限，否则保留
String? resolveQuadrantColor(String? current, int prev, int next) {
  if (current != null && isSameColor(current, quadrantColor(prev))) {
    return quadrantColor(next);
  }
  return current;
}

/// 新建表单的（象限, 颜色）：从空表单（象限 4、默认色）出发，有预选象限时等同在表单里点了它
(int, String) presetQuadrantColor(int? quadrant) {
  const blankQuadrant = 4;
  if (quadrant != null && quadrant >= 1 && quadrant <= 4) {
    return (
      quadrant,
      resolveQuadrantColor(kDefaultTodoColor, blankQuadrant, quadrant)!,
    );
  }
  return (blankQuadrant, kDefaultTodoColor);
}

/// 把某个象限的新相对顺序合并回全局顺序（`mergeQuadrantOrder`）
List<int> mergeQuadrantOrder(List<int> global, List<int> quadrant) {
  final queue = List<int>.of(quadrant);
  final merged = <int>[];
  for (final id in global) {
    if (quadrant.contains(id)) {
      merged.add(queue.isEmpty ? id : queue.removeAt(0));
    } else {
      merged.add(id);
    }
  }
  merged.addAll(queue);
  return merged;
}

/// 把 `id` 移到 `index`（`index` 按去掉 `id` 之后的列表计）
List<int> moveTo(List<int> order, int id, int index) {
  final next = order.where((x) => x != id).toList();
  next.insert(index.clamp(0, next.length), id);
  return next;
}

/// `"1,3,5"` → `[1, 3, 5]`（只留 1..7）
List<int> parseWeekdays(String? value) => (value ?? '')
    .split(',')
    .map((s) => int.tryParse(s.trim()))
    .whereType<int>()
    .where((d) => d >= 1 && d <= 7)
    .toList();

/// 重复提醒的简短说明（`TodoItem.vue` 的 `repeatTooltip`）；没开重复时空串
String repeatTooltip(Todo todo) {
  if (!todo.repeatEnabled) return '';
  final kind = todo.repeatType;
  if (kind == null || kind.isEmpty) return '';
  final interval = todo.repeatInterval == 0 ? 1 : todo.repeatInterval;
  const names = ['一', '二', '三', '四', '五', '六', '日'];
  switch (kind) {
    case 'daily':
      return interval == 1 ? '每天重复' : '每 $interval 天重复';
    case 'weekly':
      final days = (todo.repeatWeekdays ?? '')
          .split(',')
          .where((d) => d.isNotEmpty)
          .map((d) {
            final n = int.tryParse(d.trim());
            return (n != null && n >= 1 && n <= 7) ? names[n - 1] : d;
          })
          .toList();
      final prefix = interval == 1 ? '每周' : '每 $interval 周';
      return days.isEmpty ? prefix : '$prefix 周${days.join('、')}';
    case 'monthly':
      final day = (todo.repeatMonthDay ?? 0) != 0 ? todo.repeatMonthDay! : 1;
      return interval == 1 ? '每月 $day 号' : '每 $interval 月 $day 号';
    default:
      return '重复提醒';
  }
}

/// 待办行的提醒时间 `MM-DD HH:mm`（仅日期补 09:00；无法解析 `null`）
String? notifyText(Todo todo) {
  final dt = parseLocalDateTime(todo.notifyAt, DateTimeKind.notify);
  return dt == null ? null : formatMdHm(dt);
}

/// 待办行的截止时间 `MM-DD HH:mm`（仅日期补 23:59；无法解析 `null`）
String? endText(Todo todo) {
  final dt = parseLocalDateTime(todo.endTime, DateTimeKind.end);
  return dt == null ? null : formatMdHm(dt);
}

/// 未完成且截止时间已过
bool isOverdue(Todo todo, DateTime now) {
  if (todo.completed) return false;
  final dt = parseLocalDateTime(todo.endTime, DateTimeKind.end);
  return dt != null && dt.isBefore(now);
}

/// 重复设置（只读文案用）
class RepeatSummary {
  const RepeatSummary(this.kind, this.interval, this.weekdays, this.monthDay);

  final RepeatType kind;
  final int interval;
  final List<int> weekdays;
  final int monthDay;
}

/// 只读详情里的提醒徽章文案（`notifyStatusText`；空串 = 不显示）
String notifyStatusText(
  RepeatSummary? repeat,
  String? notifyAt,
  int notifyBefore,
) {
  String fmt(String v) {
    final dt = parseLocalDateTime(v, DateTimeKind.notify);
    return dt == null ? v : formatYmdHm(dt);
  }

  if (repeat != null) {
    var text = '每 ${repeat.interval} ${repeat.kind.unit}重复';
    if (repeat.kind == RepeatType.weekly && repeat.weekdays.isNotEmpty) {
      final names = kWeekdays
          .where((d) => repeat.weekdays.contains(d.$1))
          .map((d) => d.$2);
      text += '（${names.join('、')}）';
    } else if (repeat.kind == RepeatType.monthly) {
      text += '（每月 ${repeat.monthDay} 号）';
    }
    if (notifyAt != null) text += '，下次 ${fmt(notifyAt)}';
    return text;
  }
  if (notifyAt == null) return '';
  var text = '提醒 ${fmt(notifyAt)}';
  if (notifyBefore > 0) text += '（提前 $notifyBefore 分钟）';
  return text;
}

/// 只读详情里所属清单徽章的文案
String listBadgeText(String name) => '所属清单：$name';

// ---------------------------------------------------------------------------
// 清单
// ---------------------------------------------------------------------------

/// 两个清单名是否冲突（去首尾空白后不区分大小写，同 core `lists::names_conflict`）
bool namesConflict(String a, String b) =>
    a.trim().toLowerCase() == b.trim().toLowerCase();

/// 新清单的默认名称："清单" 没被占用就用它，否则从 2 开始找第一个空闲序号
String nextListName(Iterable<String> existing) {
  final names = existing.toList();
  bool taken(String name) => names.any((e) => namesConflict(e, name));
  if (!taken(kNewListName)) return kNewListName;
  for (var n = 2; ; n++) {
    final name = '$kNewListName $n';
    if (!taken(name)) return name;
  }
}

/// 删除清单的确认文字（默认清单可能已改名，用它现在的名字）
String deleteListMessage(String name, int todos, String defaultName) =>
    todos == 0
    ? '确定删除清单「$name」吗？'
    : '确定删除清单「$name」吗？$todos 项待办将移到「$defaultName」。';

/// 清单名校验的结果
sealed class NameCheck {
  const NameCheck();
}

/// 与原名相同：什么都不做
class NameUnchanged extends NameCheck {
  const NameUnchanged();
}

/// 可以写库（规范化后的名字）
class NameAccepted extends NameCheck {
  const NameAccepted(this.name);
  final String name;
}

/// 不写库，提示这段文字
class NameRejected extends NameCheck {
  const NameRejected(this.message);
  final String message;
}

/// 改名 / 新建的校验（core `lists::normalize_name` 由调用方传入；`others` 是其它清单的名字；
/// 新建时 `current` 传 `null`）
NameCheck checkListName(
  String draft,
  String? current,
  Iterable<String> others,
  String Function(String) normalize,
) {
  final String name;
  try {
    name = normalize(draft);
  } catch (e) {
    return NameRejected(errorDetail(e));
  }
  if (current != null && name == current) return const NameUnchanged();
  for (final other in others) {
    if (namesConflict(other, name)) {
      return NameRejected('已有同名清单「${other.trim()}」');
    }
  }
  return NameAccepted(name);
}

/// 清单列表变了之后「清单」下拉的（选择, 预选）：预选的清单不在了 → 默认清单；选中的不在了 → 回到预选
(int, int) reconcileListChoice(
  int selected,
  int original,
  bool Function(int) exists,
) {
  final o = exists(original) ? original : kDefaultListId;
  final s = exists(selected) ? selected : o;
  return (s, o);
}

/// 「移动到」的目标：其它清单（按清单顺序，不含待办现在的清单）
List<TodoList> moveTargets(List<TodoList> lists, int current) =>
    lists.where((l) => l.id != current).toList();

/// 没有其它清单时的说明
const String kNoOtherLists = '没有其它清单';

// ---------------------------------------------------------------------------
// 日历的清单筛选（`null` = 全部，含以后新建的清单）
// ---------------------------------------------------------------------------

/// 实际生效的筛选：去掉已不存在的清单，空了回到"全部"
List<int>? effectiveCalendarFilter(List<int>? filter, List<int> listIds) {
  if (filter == null) return null;
  final kept = filter.where(listIds.contains).toList();
  return kept.isEmpty ? null : kept;
}

/// 点了某个清单之后的筛选：从"全部"取消一个 = 其余清单；勾满或一个不剩回到"全部"
List<int>? nextCalendarFilter(List<int>? current, List<int> lists, int id) {
  if (!lists.contains(id)) return current == null ? null : List.of(current);
  final ids = current == null
      ? List<int>.of(lists)
      : lists.where(current.contains).toList();
  if (ids.contains(id)) {
    ids.remove(id);
  } else {
    ids.add(id);
  }
  if (ids.isEmpty || lists.every(ids.contains)) return null;
  ids.sort();
  return ids;
}

/// 日历上新建的待办建到哪个清单：筛选恰好只选了一个、且它还在 → 它；其余 → 默认清单
int newTodoListIdForCalendar(List<int>? filter, bool Function(int) exists) {
  if (filter != null && filter.length == 1 && exists(filter.first)) {
    return filter.first;
  }
  return kDefaultListId;
}

// ---------------------------------------------------------------------------
// 错误与同步结果的文案
// ---------------------------------------------------------------------------

const int _maxDetailLength = 300;

/// 异常 → 面向用户的详情（Rust 的错误是中文 `String`，以异常抛出）
String errorDetail(Object error) {
  final String raw;
  if (error is String) {
    raw = error;
  } else {
    raw = error.toString();
  }
  final trimmed = raw.trim();
  if (trimmed.runes.length > _maxDetailLength) {
    return '${String.fromCharCodes(trimmed.runes.take(_maxDetailLength))}…';
  }
  return trimmed;
}

/// `操作描述：错误详情`（全角冒号；详情为空时只有操作描述）
String errorText(String prefix, Object error) {
  final detail = errorDetail(error);
  return detail.isEmpty ? prefix : '$prefix：$detail';
}

/// 错误是否为"已有同步在进行"
bool isSyncBusyError(Object error) => errorDetail(error).contains('同步正在进行中');

String _statusText(SyncStatus status) => switch (status) {
  SyncStatus.noChanges => '已是最新，没有需要同步的更改',
  SyncStatus.pulled => '已从云端拉取更新',
  SyncStatus.pushed => '已将本地更改推送到云端',
  SyncStatus.merged => '已合并本地与云端的更改',
};

/// 同步结果提示（`describeSyncReport`）
String describeSyncReport(SyncReport report) {
  final counters = [
    (report.todosInserted, '新增待办'),
    (report.todosUpdated, '更新待办'),
    (report.todosDeleted, '删除待办'),
    (report.subtasksInserted, '新增子任务'),
    (report.subtasksUpdated, '更新子任务'),
    (report.subtasksDeleted, '删除子任务'),
    (report.listsInserted, '新增清单'),
    (report.listsUpdated, '更新清单'),
    (report.listsDeleted, '删除清单'),
    (report.imagesDownloaded, '下载图片'),
    (report.imagesUploaded, '上传图片'),
  ];
  final parts = [
    for (final (n, label) in counters)
      if (n > 0) '$label $n',
    if (report.settingsApplied) '已应用云端设置',
  ];
  final base = _statusText(report.status);
  return parts.isEmpty ? base : '$base（${parts.join('，')}）';
}

/// 跳过记录的警告；没有跳过时 `null`
String? describeSkippedRecords(SyncReport report) => report.recordsSkipped > 0
    ? '有 ${report.recordsSkipped} 条云端记录无法识别，已跳过（未删除任何本地数据）'
    : null;
