// 时间的解析与显示（界面用）。规则移植自 core `db::time`（`parse_local_datetime_with`）与
// PC `util/datetime.rs`：存储一律 `YYYY-MM-DD HH:MM:SS`（本地墙钟），读取兼容空格 / `T`、有无秒、小数秒、
// `Z` / `±HH:MM` / `±HHMM` / `±HH` 后缀（换算成本机墙钟）、仅日期（按字段补默认时刻）。
//
// 写库前的规范化与"提醒时间改没改"的判断都在 Rust 里做；这里只负责把选择器的值拼成规范字符串、把库里的值拆回选择器。

/// 字段种类：仅日期时补的默认时刻不同
enum DateTimeKind {
  /// 开始：00:00
  start,

  /// 截止：23:59
  end,

  /// 提醒：09:00
  notify,

  /// 时间戳（`createdAt` 等）：00:00
  generic,
}

/// 一天里的时刻（不依赖 Material 的 `TimeOfDay`，逻辑层可单测）
class HourMinute {
  const HourMinute(this.hour, this.minute);

  final int hour;
  final int minute;

  @override
  bool operator ==(Object other) =>
      other is HourMinute && other.hour == hour && other.minute == minute;

  @override
  int get hashCode => Object.hash(hour, minute);

  @override
  String toString() => '${_two(hour)}:${_two(minute)}';
}

extension DateTimeKindDefault on DateTimeKind {
  HourMinute get defaultTime => switch (this) {
    DateTimeKind.start || DateTimeKind.generic => const HourMinute(0, 0),
    DateTimeKind.end => const HourMinute(23, 59),
    DateTimeKind.notify => const HourMinute(9, 0),
  };
}

String _two(int v) => v.toString().padLeft(2, '0');

bool _allDigits(String s) =>
    s.isNotEmpty && s.codeUnits.every((c) => c >= 0x30 && c <= 0x39);

/// 严格的 `YYYY-MM-DD`（不接受 2 月 30 日这类会被 DateTime 进位的日期）
DateTime? _parseDate(String s) {
  if (s.length != 10 || s[4] != '-' || s[7] != '-') return null;
  final y = s.substring(0, 4), m = s.substring(5, 7), d = s.substring(8, 10);
  if (!_allDigits(y) || !_allDigits(m) || !_allDigits(d)) return null;
  final year = int.parse(y), month = int.parse(m), day = int.parse(d);
  if (month < 1 || month > 12 || day < 1) return null;
  final date = DateTime(year, month, day);
  if (date.year != year || date.month != month || date.day != day) return null;
  return date;
}

/// `+08:00` / `+0800` / `+08` / `-05:30` → 秒
int? _parseOffset(String s) {
  if (s.isEmpty) return null;
  final sign = switch (s[0]) {
    '+' => 1,
    '-' => -1,
    _ => 0,
  };
  if (sign == 0) return null;
  final body = s.substring(1);
  String h, m;
  if (body.length == 2) {
    h = body;
    m = '00';
  } else if (body.length == 4) {
    h = body.substring(0, 2);
    m = body.substring(2);
  } else if (body.length == 5 && body[2] == ':') {
    h = body.substring(0, 2);
    m = body.substring(3);
  } else {
    return null;
  }
  if (!_allDigits(h) || !_allDigits(m)) return null;
  final hh = int.parse(h), mm = int.parse(m);
  if (hh > 23 || mm > 59) return null;
  return sign * (hh * 3600 + mm * 60);
}

/// `HH:MM[:SS][.fff]`（小数秒截断）→ (时, 分, 秒)
List<int>? _parseTime(String s) {
  var main = s;
  final dot = s.indexOf('.');
  if (dot >= 0) {
    final frac = s.substring(dot + 1);
    if (!_allDigits(frac)) return null;
    main = s.substring(0, dot);
  }
  final parts = main.split(':');
  if (parts.length != 2 && parts.length != 3) return null;
  if (parts.any((p) => p.length != 2 || !_allDigits(p))) return null;
  final nums = parts.map(int.parse).toList();
  if (nums[0] > 23 || nums[1] > 59 || (nums.length == 3 && nums[2] > 59)) {
    return null;
  }
  return [nums[0], nums[1], nums.length == 3 ? nums[2] : 0];
}

/// 解析库里的时间（任意兼容形态）为本机墙钟；无法识别返回 `null`
DateTime? parseLocalDateTime(String? value, DateTimeKind kind) {
  if (value == null) return null;
  final s = value.trim();
  if (s.length < 10) return null;
  final date = _parseDate(s.substring(0, 10));
  if (date == null) return null;
  final rest = s.substring(10);
  if (rest.isEmpty) {
    final t = kind.defaultTime;
    return DateTime(date.year, date.month, date.day, t.hour, t.minute);
  }
  final sep = rest[0];
  if (sep != ' ' && sep != 'T' && sep != 't') return null;
  var timePart = rest.substring(1);
  int? offset;
  if (timePart.endsWith('Z') || timePart.endsWith('z')) {
    offset = 0;
    timePart = timePart.substring(0, timePart.length - 1);
  } else {
    final pos = timePart.lastIndexOf(RegExp(r'[+-]'));
    if (pos >= 0) {
      offset = _parseOffset(timePart.substring(pos));
      if (offset == null) return null;
      timePart = timePart.substring(0, pos);
    }
  }
  final time = _parseTime(timePart);
  if (time == null) return null;
  if (offset == null) {
    return DateTime(date.year, date.month, date.day, time[0], time[1], time[2]);
  }
  final utc = DateTime.utc(
    date.year,
    date.month,
    date.day,
    time[0],
    time[1],
    time[2],
  ).subtract(Duration(seconds: offset));
  final local = utc.toLocal();
  return DateTime(
    local.year,
    local.month,
    local.day,
    local.hour,
    local.minute,
    local.second,
  );
}

/// 规范存储格式 `YYYY-MM-DD HH:MM:SS`
String formatCanonical(DateTime dt) =>
    '${formatYmd(dt)} ${_two(dt.hour)}:${_two(dt.minute)}:${_two(dt.second)}';

/// `YYYY-MM-DD`
String formatYmd(DateTime dt) =>
    '${dt.year.toString().padLeft(4, '0')}-${_two(dt.month)}-${_two(dt.day)}';

/// `HH:mm`
String formatHm(DateTime dt) => '${_two(dt.hour)}:${_two(dt.minute)}';

/// `MM-DD HH:mm`（待办行的提醒时间）
String formatMdHm(DateTime dt) =>
    '${_two(dt.month)}-${_two(dt.day)} ${formatHm(dt)}';

/// `YYYY-MM-DD HH:mm`（详情里的提醒文案）
String formatYmdHm(DateTime dt) => '${formatYmd(dt)} ${formatHm(dt)}';

/// 选择器的值（日期 + 可选时刻）→ 规范存储格式；没有日期 = 没有值，没有时刻补字段的默认时刻
String? composeDateTime(DateTime? date, HourMinute? time, DateTimeKind kind) {
  if (date == null) return null;
  final t = time ?? kind.defaultTime;
  return formatCanonical(
    DateTime(date.year, date.month, date.day, t.hour, t.minute),
  );
}

/// 库里的值 → 选择器的值（日期、时刻）；无法识别时 `null`
({DateTime date, HourMinute time})? splitDateTime(
  String? value,
  DateTimeKind kind,
) {
  final dt = parseLocalDateTime(value, kind);
  if (dt == null) return null;
  return (
    date: DateTime(dt.year, dt.month, dt.day),
    time: HourMinute(dt.hour, dt.minute),
  );
}

/// 只取日期部分
DateTime dateOnly(DateTime dt) => DateTime(dt.year, dt.month, dt.day);

/// 上次同步时间的显示（`YYYY-MM-DD HH:mm`；无法识别原样返回）
String formatLastSync(String value) {
  final dt = parseLocalDateTime(value, DateTimeKind.generic);
  return dt == null ? value : formatYmdHm(dt);
}
