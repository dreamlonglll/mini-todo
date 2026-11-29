// 日历页（PC `windows/calendar_window/` 的手机版）：月视图（周一开头 6×7），每格 公历日 + 农历文字（节日 / 节气高亮）
// + 法定节假日「休」/ 调休「班」角标 + 跨天的待办条（按行拆段、泳道避让，每格最多两条，多的显示"+N"）。
// 显示所有清单的待办（含已完成），可按清单筛选（只在本次运行内记住）。点某天在下方列出当天的待办；
// 「+」或长按某天新建，预填开始时间 = 那天 00:00，清单 = 筛选恰好只选了一个时是它、否则默认清单。左右滑动切换月份。

import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../data/repository.dart';
import '../../logic/calendar_logic.dart';
import '../../logic/datetime.dart';
import '../../logic/todo_logic.dart';
import '../../state/app_state.dart';
import '../editor/editor_page.dart';
import '../ep_icon.dart';
import '../home/todo_actions.dart';
import '../home/todo_row.dart';
import '../theme.dart';

const double _rowHeight = 76;
const double _barTop = 34;
const double _barHeight = 13;
const double _barGap = 2;
const int _visibleLanes = 2;

class CalendarPage extends StatefulWidget {
  const CalendarPage({super.key, this.initialDay});

  /// 打开时选中的日期（默认今天；测试用）
  final DateTime? initialDay;

  @override
  State<CalendarPage> createState() => _CalendarPageState();
}

class _CalendarPageState extends State<CalendarPage> {
  late DateTime _selected = dateOnly(widget.initialDay ?? DateTime.now());
  late int _year = _selected.year;
  late int _month = _selected.month;

  /// `YYYY-MM-DD` → 农历（按月缓存）
  final Map<String, LunarDay> _lunar = {};
  final Set<String> _lunarLoaded = {};

  /// 按年的节假日：`YYYY-MM-DD` → 信息（只缓存成功的结果）
  final Map<int, Map<String, HolidayInfo>> _holidays = {};
  final Set<int> _holidayLoading = {};

  @override
  void initState() {
    super.initState();
    _ensureMonthData();
  }

  void _ensureMonthData() {
    final cells = monthCells(_year, _month, DateTime.now());
    final key = '$_year-$_month';
    if (!_lunarLoaded.contains(key)) {
      try {
        final days = context.read<AppState>().repo.lunarDays(
          formatYmd(cells.first.date),
          cells.length,
        );
        for (final d in days) {
          _lunar[d.date] = d;
        }
        _lunarLoaded.add(key);
      } catch (_) {
        // 农历算不出来时只是不显示
      }
    }
    for (final year in holidayYears(_year, _month)) {
      _loadHolidays(year);
    }
  }

  Future<void> _loadHolidays(int year) async {
    if (_holidays.containsKey(year) || _holidayLoading.contains(year)) return;
    _holidayLoading.add(year);
    try {
      final list = await context.read<AppState>().repo.fetchHolidays(year);
      if (!mounted) return;
      if (list.isNotEmpty) {
        setState(() => _holidays[year] = {for (final h in list) h.date: h});
      }
    } catch (_) {
      // 节假日拿不到时静默（下次进入日历再试）
    } finally {
      _holidayLoading.remove(year);
    }
  }

  HolidayInfo? _holiday(DateTime day) => _holidays[day.year]?[formatYmd(day)];

  void _shift(int delta) {
    final (year, month) = shiftMonth(_year, _month, delta);
    setState(() {
      _year = year;
      _month = month;
      _ensureMonthData();
    });
  }

  void _goToday() {
    final today = dateOnly(DateTime.now());
    setState(() {
      _selected = today;
      _year = today.year;
      _month = today.month;
      _ensureMonthData();
    });
  }

  void _select(DateTime day) {
    setState(() {
      _selected = day;
      if (day.year != _year || day.month != _month) {
        _year = day.year;
        _month = day.month;
        _ensureMonthData();
      }
    });
  }

  void _newTodo(DateTime day) {
    final state = context.read<AppState>();
    openTodoEditor(
      context,
      preset: NewTodoPreset(
        listId: newTodoListIdForCalendar(
          state.calendarFilter,
          state.listExists,
        ),
        startTime: newTodoStartTime(day),
      ),
    );
  }

  Future<void> _showFilter() => showModalBottomSheet<void>(
    context: context,
    builder: (context) => SafeArea(
      child: Consumer<AppState>(
        builder: (context, state, _) {
          final filter = state.calendarFilter;
          return ConstrainedBox(
            constraints: BoxConstraints(
              maxHeight: MediaQuery.sizeOf(context).height * 0.6,
            ),
            child: ListView(
              shrinkWrap: true,
              children: [
                CheckboxListTile(
                  title: const Text('全部清单'),
                  value: filter == null,
                  onChanged: (_) => state.showAllListsInCalendar(),
                ),
                const Divider(height: 1),
                for (final list in state.lists)
                  CheckboxListTile(
                    title: Text(list.name, overflow: TextOverflow.ellipsis),
                    value: filter == null || filter.contains(list.id),
                    onChanged: (_) => state.toggleCalendarFilter(list.id),
                  ),
              ],
            ),
          );
        },
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final state = context.watch<AppState>();
    final colors = AppColors.of(context);
    final today = dateOnly(DateTime.now());
    final cells = monthCells(_year, _month, today);
    final todos = state.calendarTodos();
    final bars = calendarBars(cells, todos);
    final byId = {for (final t in todos) t.id: t};
    final dayTodos = todos.where((t) => todoCoversDay(t, _selected)).toList()
      ..sort(compareByStart);
    final filtered = state.calendarFilter != null;

    return Scaffold(
      appBar: AppBar(
        title: const Text('日历'),
        actions: [
          IconButton(
            tooltip: '按清单筛选',
            icon: EpIcon(Ep.filter, color: filtered ? kPrimary : null),
            onPressed: _showFilter,
          ),
          TextButton(onPressed: _goToday, child: const Text('今天')),
          const SizedBox(width: 4),
        ],
      ),
      floatingActionButton: FloatingActionButton(
        tooltip: '在这一天新建待办',
        onPressed: () => _newTodo(_selected),
        child: const EpIcon(Ep.plus, color: Colors.white, size: 24),
      ),
      body: CustomScrollView(
        slivers: [
          SliverToBoxAdapter(
            child: _MonthHeader(
              text: monthText(_year, _month),
              onPrev: () => _shift(-1),
              onNext: () => _shift(1),
            ),
          ),
          SliverToBoxAdapter(child: _WeekdayHeader(colors: colors)),
          SliverToBoxAdapter(
            child: GestureDetector(
              onHorizontalDragEnd: (details) {
                final v = details.primaryVelocity ?? 0;
                if (v < -250) _shift(1);
                if (v > 250) _shift(-1);
              },
              child: LayoutBuilder(
                builder: (context, constraints) {
                  final cellWidth = constraints.maxWidth / 7;
                  return Column(
                    children: [
                      for (var row = 0; row < 6; row++)
                        _buildRow(
                          row,
                          cells,
                          bars.where((b) => b.row == row).toList(),
                          byId,
                          cellWidth,
                          colors,
                        ),
                    ],
                  );
                },
              ),
            ),
          ),
          SliverToBoxAdapter(child: _dayHeader(colors, dayTodos.length)),
          if (dayTodos.isEmpty)
            SliverToBoxAdapter(
              child: Padding(
                padding: const EdgeInsets.symmetric(vertical: 24),
                child: Center(
                  child: Text(
                    '这一天没有待办',
                    style: TextStyle(color: colors.textTertiary, fontSize: 13),
                  ),
                ),
              ),
            )
          else
            SliverList.list(
              children: [
                for (final todo in dayTodos)
                  GestureDetector(
                    onLongPress: () => showTodoMenu(context, todo),
                    child: Row(
                      children: [
                        Expanded(
                          child: TodoRow(
                            todo: todo,
                            onTap: () =>
                                openTodoEditor(context, todoId: todo.id),
                            onToggle: () => toggleTodo(context, todo),
                          ),
                        ),
                        Padding(
                          padding: const EdgeInsets.only(right: 12),
                          child: Text(
                            state.listName(state.effectiveListIdOf(todo.id)),
                            style: TextStyle(
                              fontSize: FontSizes.small,
                              color: colors.textTertiary,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
              ],
            ),
          const SliverToBoxAdapter(child: SizedBox(height: 96)),
        ],
      ),
    );
  }

  Widget _dayHeader(AppColors colors, int count) {
    const weekdayNames = ['一', '二', '三', '四', '五', '六', '日'];
    final lunar = _lunar[formatYmd(_selected)];
    final holiday = _holiday(_selected);
    final parts = [
      '${_selected.month}月${_selected.day}日 周${weekdayNames[_selected.weekday - 1]}',
      if (lunar != null) lunar.fullText,
      if (holiday != null) '${holiday.name}${holiday.isOffDay ? '（休）' : '（班）'}',
    ];
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 14, 16, 6),
      child: Row(
        children: [
          Expanded(
            child: Text(
              parts.join(' · '),
              style: TextStyle(
                fontSize: 13,
                fontWeight: FontWeight.w600,
                color: colors.textSecondary,
              ),
            ),
          ),
          if (count > 0)
            Text(
              '$count 项',
              style: TextStyle(
                fontSize: FontSizes.meta,
                color: colors.textTertiary,
              ),
            ),
        ],
      ),
    );
  }

  Widget _buildRow(
    int row,
    List<CalendarCell> cells,
    List<TodoBar> bars,
    Map<int, Todo> byId,
    double cellWidth,
    AppColors colors,
  ) {
    // 每格藏起来的条数（泳道超过可见数的）
    final hidden = List<int>.filled(7, 0);
    for (final bar in bars) {
      if (bar.lane < _visibleLanes || bar.endCol < bar.startCol) continue;
      for (var c = bar.startCol; c <= bar.endCol; c++) {
        hidden[c]++;
      }
    }
    return SizedBox(
      height: _rowHeight,
      child: Stack(
        children: [
          Row(
            children: [
              for (var col = 0; col < 7; col++)
                SizedBox(
                  width: cellWidth,
                  height: _rowHeight,
                  child: _DayCell(
                    cell: cells[row * 7 + col],
                    selected: sameDay(cells[row * 7 + col].date, _selected),
                    lunar: _lunar[formatYmd(cells[row * 7 + col].date)],
                    holiday: _holiday(cells[row * 7 + col].date),
                    hiddenCount: hidden[col],
                    colors: colors,
                    onTap: () => _select(cells[row * 7 + col].date),
                    onLongPress: () => _newTodo(cells[row * 7 + col].date),
                  ),
                ),
            ],
          ),
          for (final bar in bars)
            if (bar.lane < _visibleLanes &&
                bar.endCol >= bar.startCol &&
                byId[bar.todoId] != null)
              Positioned(
                left: bar.startCol * cellWidth + 2,
                width: (bar.endCol - bar.startCol + 1) * cellWidth - 4,
                top: _barTop + bar.lane * (_barHeight + _barGap),
                height: _barHeight,
                child: IgnorePointer(
                  child: _Bar(todo: byId[bar.todoId]!, showTitle: bar.isStart),
                ),
              ),
        ],
      ),
    );
  }
}

class _MonthHeader extends StatelessWidget {
  const _MonthHeader({
    required this.text,
    required this.onPrev,
    required this.onNext,
  });

  final String text;
  final VoidCallback onPrev;
  final VoidCallback onNext;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 4),
      child: Row(
        children: [
          IconButton(
            tooltip: '上一月',
            icon: const EpIcon(Ep.arrowLeft, size: 18),
            onPressed: onPrev,
          ),
          Expanded(
            child: Text(
              text,
              textAlign: TextAlign.center,
              style: TextStyle(
                fontSize: 16,
                fontWeight: FontWeight.w600,
                color: colors.textPrimary,
              ),
            ),
          ),
          IconButton(
            tooltip: '下一月',
            icon: const EpIcon(Ep.arrowRight, size: 18),
            onPressed: onNext,
          ),
        ],
      ),
    );
  }
}

class _WeekdayHeader extends StatelessWidget {
  const _WeekdayHeader({required this.colors});

  final AppColors colors;

  @override
  Widget build(BuildContext context) => Container(
    padding: const EdgeInsets.symmetric(vertical: 6),
    decoration: BoxDecoration(
      border: Border(bottom: BorderSide(color: colors.border, width: 0.5)),
    ),
    child: Row(
      children: [
        for (final name in ['一', '二', '三', '四', '五', '六', '日'])
          Expanded(
            child: Text(
              name,
              textAlign: TextAlign.center,
              style: TextStyle(
                fontSize: FontSizes.meta,
                fontWeight: FontWeight.w500,
                color: colors.textSecondary,
              ),
            ),
          ),
      ],
    ),
  );
}

class _DayCell extends StatelessWidget {
  const _DayCell({
    required this.cell,
    required this.selected,
    required this.lunar,
    required this.holiday,
    required this.hiddenCount,
    required this.colors,
    required this.onTap,
    required this.onLongPress,
  });

  final CalendarCell cell;
  final bool selected;
  final LunarDay? lunar;
  final HolidayInfo? holiday;
  final int hiddenCount;
  final AppColors colors;
  final VoidCallback onTap;
  final VoidCallback onLongPress;

  @override
  Widget build(BuildContext context) {
    final faded = cell.isCurrentMonth ? 1.0 : 0.4;
    final lunarText = lunar;
    final (lunarColor, lunarWeight) = switch (lunarText?.kind) {
      LunarTextKind.festival => (kDanger, FontWeight.w500),
      LunarTextKind.solarTerm => (kSuccess, FontWeight.w500),
      _ => (colors.textTertiary, FontWeight.normal),
    };
    final day = Text(
      '${cell.date.day}',
      style: TextStyle(
        fontSize: 13,
        fontWeight: FontWeight.w500,
        color: cell.isToday ? Colors.white : colors.textPrimary,
      ),
    );
    final h = holiday;
    return Semantics(
      button: true,
      selected: selected,
      label: formatYmd(cell.date),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: onTap,
        onLongPress: onLongPress,
        child: Container(
          decoration: BoxDecoration(
            color: selected ? colors.rowHighlight : null,
            border: Border(
              bottom: BorderSide(color: colors.border, width: 0.5),
              right: BorderSide(color: colors.border, width: 0.5),
            ),
          ),
          padding: const EdgeInsets.only(top: 2),
          child: Opacity(
            opacity: faded,
            child: Column(
              children: [
                SizedBox(
                  height: 20,
                  child: Row(
                    mainAxisAlignment: MainAxisAlignment.center,
                    children: [
                      if (cell.isToday)
                        Container(
                          width: 20,
                          height: 20,
                          alignment: Alignment.center,
                          decoration: const BoxDecoration(
                            color: kPrimary,
                            shape: BoxShape.circle,
                          ),
                          child: day,
                        )
                      else
                        day,
                      if (h != null)
                        Container(
                          margin: const EdgeInsets.only(left: 2),
                          padding: const EdgeInsets.symmetric(
                            horizontal: 2,
                            vertical: 1,
                          ),
                          decoration: BoxDecoration(
                            color: h.isOffDay ? kHolidayOff : kHolidayWork,
                            borderRadius: BorderRadius.circular(2),
                          ),
                          child: Text(
                            h.isOffDay ? '休' : '班',
                            style: const TextStyle(
                              fontSize: 8,
                              height: 1,
                              color: Colors.white,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                        ),
                    ],
                  ),
                ),
                SizedBox(
                  height: 12,
                  child: Text(
                    lunarText?.text ?? '',
                    maxLines: 1,
                    overflow: TextOverflow.clip,
                    style: TextStyle(
                      fontSize: 9,
                      height: 1.2,
                      color: lunarColor,
                      fontWeight: lunarWeight,
                    ),
                  ),
                ),
                const Spacer(),
                if (hiddenCount > 0)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 1),
                    child: Text(
                      '+$hiddenCount',
                      style: TextStyle(
                        fontSize: 9,
                        height: 1.1,
                        color: colors.textTertiary,
                      ),
                    ),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _Bar extends StatelessWidget {
  const _Bar({required this.todo, required this.showTitle});

  final Todo todo;
  final bool showTitle;

  @override
  Widget build(BuildContext context) => Opacity(
    opacity: todo.completed ? 0.5 : 1,
    child: Container(
      padding: const EdgeInsets.symmetric(horizontal: 3),
      alignment: Alignment.centerLeft,
      decoration: BoxDecoration(
        color: todoColor(todo.color),
        borderRadius: BorderRadius.circular(3),
      ),
      child: showTitle
          ? Text(
              todo.title,
              maxLines: 1,
              overflow: TextOverflow.clip,
              softWrap: false,
              style: TextStyle(
                fontSize: 9.5,
                height: 1.2,
                color: Colors.white,
                decoration: todo.completed ? TextDecoration.lineThrough : null,
                decorationColor: Colors.white,
              ),
            )
          : null,
    ),
  );
}
