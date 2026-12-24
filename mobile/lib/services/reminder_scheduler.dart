// 提醒通知的调度（PC `services/scheduler.rs` 的手机版）。
//
// PC 是后台线程每分钟扫一次 core `run_due`；手机进程随时会被杀，所以改成"core 算出接下来的触发时刻 → 交给系统排程"：
//
// ```text
// refresh()：
//   1. 结算：记录里触发时刻已过、系统里已经不挂着的 = 系统已经弹过 → settleDueReminders(这些)
//            core run_due：弹过的静默推进（重复 → 下一次，否则 notified = 1）；没弹过的（别的设备同步来、
//            触发时刻已过；闹钟迟到还没响、或被「强行停止」清掉的）推进后返回 → 这里立即补弹（同 PC 的补发）
//   2. 重排：upcomingReminders(30 天, 60 条) 与记录对比：没变的（同一 (待办, 触发时刻, 标题, 正文, 精确与否, 时区)
//            且还挂着）保留，其余还挂着的取消（只取消没到点的，通知栏里已经显示的不动），新的分配通知 id 排上。
//            启动后的第一次，保留的也用原来的通知 id 重新交给系统一遍
//   3. 保存记录（通知 id ↔ (待办, 触发时刻)）
// ```
//
// 为什么启动后要全部重新交一遍："还挂着"看的是插件自己的记录，不是系统闹钟。用户「强行停止」App 时系统清掉闹钟、记录还在，
// 只看记录就一条都不会重排。强行停止一定会杀进程，所以每次启动补这一遍就够了；同一个通知 id 再排是替换，闹钟还在时也不会
// 变成两条。界面不等它（逐条调用平台，中间让出事件循环）。
//
// 触发时机：启动、回到前台（先结算再重排）、本地数据变了（写操作、同步拉到变化；去抖 2 秒）、
// 前台时每分钟检查一次"有没有排过的已经到点"（到点后尽快结算，状态随同步传到其它设备，同 PC 的每分钟检查）。
// 所有步骤串行（单飞：在途时只记一次补跑），不会重复弹。
//
// 规则（到期判断、提前量、重复推进、正文）全在 core `reminder`；这里只做排程与记账。

import 'dart:async';

import 'package:flutter/foundation.dart';

import '../data/repository.dart';
import '../logic/datetime.dart';
import 'notification_platform.dart';
import 'reminder_store.dart';

/// 通知权限的状态（设置页显示）
@immutable
class ReminderPermissions {
  const ReminderPermissions({
    required this.notifications,
    required this.exactAlarms,
  });

  /// 允许发通知（Android 13+ 的 POST_NOTIFICATIONS）
  final bool notifications;

  /// 允许精确闹钟（SCHEDULE_EXACT_ALARM）；不允许时按非精确排，系统可能推迟几分钟
  final bool exactAlarms;
}

class ReminderScheduler {
  ReminderScheduler({
    required this.repo,
    required this.platform,
    required this.store,
    DateTime Function()? clock,
    this.debounce = const Duration(seconds: 2),
    this.foregroundTick = const Duration(minutes: 1),
    this.askPermission = true,
    bool rearmOnStart = true,
  }) : _rearm = rearmOnStart,
       _clock = clock ?? DateTime.now;

  /// 往后排多少天
  static const int windowDays = 30;

  /// 最多同时排多少条（Android 对单个 App 的闹钟数有上限，三星是 500）
  static const int maxScheduled = 60;

  /// 离触发不到这么久的不重新交给系统：调用在主线程上排队时闹钟可能正好弹出，再排一次就弹两次了。
  /// 万一它的闹钟已经被清掉，到点后的下一次结算（前台每分钟检查一次）会补弹
  static const Duration _rearmMargin = Duration(seconds: 5);

  /// 通知 id 上限（32 位有符号整数）
  static const int _maxId = 0x7fffffff;

  static const String _payloadPrefix = 'todo:';

  final TodoRepository repo;
  final NotificationPlatform platform;
  final ReminderStore store;
  final Duration debounce;
  final Duration foregroundTick;

  /// 第一次有带提醒的待办时是否请求通知权限。后台任务（没有界面、请求不了）里为 false，
  /// 不占用"只自动请求一次"的机会
  final bool askPermission;

  final DateTime Function() _clock;

  /// 下一次重排要把已经排过的也重新交给系统（见文件头）：启动后第一次重排做完为止。构造时 `rearmOnStart` 为 false 就不做——
  /// 后台任务每次执行都新建一个调度器，而强行停止后系统不会再跑后台任务，要等用户打开 App（界面那边会做这一遍）
  bool _rearm;

  Future<void>? _started;
  Future<void>? _initFuture;
  bool _initialized = false;
  Future<void>? _lock;
  bool _running = false;
  bool _rerun = false;
  Completer<void>? _current;
  Timer? _debounceTimer;
  Timer? _tick;
  bool _disposed = false;

  /// 最近一次保存的排程（前台每分钟检查用）
  List<ScheduledReminder> _entries = const [];

  /// 最近一次重排时有没有提醒（决定要不要第一次请求通知权限）
  bool _hasReminders = false;

  void Function(int todoId)? _onOpenTodo;
  int? _pendingOpen;

  /// 已经处理过的点击（通知 id；进程内去重。通知 id 每次分配都是新的，不会误伤）
  final Set<int> _handledTaps = {};

  /// 当前排着的（测试用）
  @visibleForTesting
  List<ScheduledReminder> get entries => _entries;

  // ------------------------------------------------------------------
  // 启动、点通知
  // ------------------------------------------------------------------

  /// 初始化平台（时区、渠道、点击回调）并做第一次结算 + 重排。重复调用返回同一个 Future
  Future<void> start() => _started ??= () async {
    await _init();
    await refresh();
  }();

  /// 只初始化平台（只做一次）；失败时之后的排程都跳过
  Future<void> _init() => _initFuture ??= () async {
    NotificationTap? launch;
    try {
      launch = await platform.initialize(_handleTap);
      _initialized = true;
    } catch (e) {
      debugPrint('[reminder] 初始化通知失败：$e');
      return;
    }
    if (launch != null) _handleTap(launch);
  }();

  /// 点了通知要打开的待办（App 在运行时直接回调；冷启动时等设置了处理函数再回调）
  set onOpenTodo(void Function(int todoId)? handler) {
    _onOpenTodo = handler;
    final pending = _pendingOpen;
    if (handler != null && pending != null) {
      _pendingOpen = null;
      handler(pending);
    }
  }

  void _handleTap(NotificationTap tap) {
    final id = todoIdFromPayload(tap.payload);
    if (id == null) return;
    // 同一次点击可能被报告两次（见 NotificationTap.id）：同一条通知只打开一次
    final notificationId = tap.id;
    if (notificationId != null && !_handledTaps.add(notificationId)) return;
    debugPrint('[reminder] 点了通知：打开待办 $id');
    final handler = _onOpenTodo;
    if (handler != null) {
      handler(id);
    } else {
      _pendingOpen = id;
    }
  }

  static String payloadFor(int todoId) => '$_payloadPrefix$todoId';

  static int? todoIdFromPayload(String? payload) =>
      payload != null && payload.startsWith(_payloadPrefix)
      ? int.tryParse(payload.substring(_payloadPrefix.length))
      : null;

  // ------------------------------------------------------------------
  // 触发
  // ------------------------------------------------------------------

  /// 本地数据变了（写操作、同步）：去抖后 [refresh]
  void scheduleRefresh() {
    if (_disposed) return;
    _debounceTimer?.cancel();
    _debounceTimer = Timer(debounce, () => unawaited(refresh()));
  }

  /// App 在前台：每 [foregroundTick] 检查一次排过的有没有到点，有就 [refresh]（结算）
  void setForeground(bool foreground) {
    _tick?.cancel();
    _tick = null;
    if (!foreground || _disposed) return;
    _tick = Timer.periodic(foregroundTick, (_) {
      final now = _clock();
      if (_entries.any((e) => _isDue(e.fireAt, now))) unawaited(refresh());
    });
  }

  /// 结算 + 重排（单飞：在途时只记一次补跑，返回在途的那次）。出错只记日志
  Future<void> refresh() async {
    if (_disposed) return;
    await _init();
    if (!_initialized) return;
    final inFlight = _current;
    if (_running && inFlight != null) {
      _rerun = true;
      return inFlight.future;
    }
    _running = true;
    final completer = _current = Completer<void>();
    try {
      do {
        _rerun = false;
        try {
          await _locked(_refreshOnce);
        } catch (e) {
          debugPrint('[reminder] 重排提醒失败：$e');
        }
      } while (_rerun && !_disposed);
    } finally {
      _running = false;
      completer.complete();
    }
    await _maybeAskPermission();
  }

  // ------------------------------------------------------------------
  // 结算 + 重排
  // ------------------------------------------------------------------

  Future<void> _refreshOnce() async {
    final data = await store.load();
    final pending = await platform.pendingIds();
    final now = _clock();

    // 1. 结算：触发时刻已过、系统里已经不挂着的 = 系统已经弹过
    final shown = [
      for (final e in data.entries)
        if (!pending.contains(e.id) && _isDue(e.fireAt, now))
          ShownReminder(todoId: e.todoId, fireAt: e.fireAt),
    ];
    final due = await repo.settleDueReminders(shown);
    final ids = _IdAllocator(data.nextId, [for (final e in data.entries) e.id]);
    for (final d in due) {
      try {
        await platform.show(
          id: ids.take(),
          title: d.title,
          body: d.body,
          payload: payloadFor(d.todoId),
        );
      } catch (e) {
        debugPrint('[reminder] 补弹提醒失败（待办 ${d.todoId}）：$e');
      }
    }

    // 2. 重排
    final exact = await _orFalse(platform.canScheduleExact);
    final zone = platform.timeZone;
    final upcoming = await repo.upcomingReminders(windowDays, maxScheduled);
    final reusable = <String, ScheduledReminder>{
      for (final e in data.entries)
        if (pending.contains(e.id) && !_isDue(e.fireAt, now))
          _key(e.todoId, e.fireAt, e.title, e.body, e.exact, e.zone): e,
    };
    // 要排的（按触发时刻先后）与它对应的已经排过的那条（没有 = 新的）
    final plan = <(UpcomingReminder, ScheduledReminder?)>[
      for (final u in upcoming)
        (
          u,
          reusable.remove(
            _key(u.todoId, u.fireAt, u.title, u.body, exact, zone),
          ),
        ),
    ];
    // 还挂着但不再需要的（待办改了 / 删了 / 完成了、刚补弹过的迟到闹钟、记录丢失的孤儿）：取消。
    // 只取消还挂着的——已经弹出、显示在通知栏里的同 id 通知不能动
    final keptIds = {for (final (_, kept) in plan) ?kept?.id};
    for (final id in pending) {
      if (keptIds.contains(id)) continue;
      try {
        await platform.cancel(id);
      } catch (e) {
        debugPrint('[reminder] 取消通知 $id 失败：$e');
      }
    }
    final scheduled = <ScheduledReminder>[];
    var fresh = 0, rearmed = 0;
    final watch = Stopwatch()..start();
    for (final (u, kept) in plan) {
      final at = parseLocalDateTime(u.fireAt, DateTimeKind.generic);
      if (kept != null) {
        final rearm =
            _rearm && at != null && at.isAfter(_clock().add(_rearmMargin));
        if (rearm) rearmed++;
        // 失败时留着原来的记录：系统里原来那个闹钟可能还在
        scheduled.add(
          rearm ? await _schedule(kept.id, u, at, exact, zone) ?? kept : kept,
        );
        continue;
      }
      fresh++;
      // 刚好过点（core 算的时候还没到）：下一次结算按"没弹过"补弹
      if (at == null || !at.isAfter(_clock())) continue;
      final entry = await _schedule(ids.take(), u, at, exact, zone);
      if (entry != null) scheduled.add(entry);
    }
    _rearm = false;
    await store.save(data.copyWith(entries: scheduled, nextId: ids.next));
    _entries = List.unmodifiable(scheduled);
    _hasReminders = upcoming.isNotEmpty || due.isNotEmpty;
    if (due.isNotEmpty || fresh + rearmed > 0) {
      debugPrint(
        '[reminder] 补弹 ${due.length} 条；排程 ${scheduled.length} 条'
        '（新排 $fresh，${rearmed > 0 ? '重新交给系统 $rearmed，' : ''}'
        '用时 ${watch.elapsedMilliseconds} ms，${exact ? '精确' : '非精确'}，$zone）'
        '${scheduled.isEmpty ? '' : '，最近一条 ${scheduled.first.fireAt}'}',
      );
    }
  }

  /// 排一条；精确闹钟被拒（权限刚被收回）时退回非精确
  Future<ScheduledReminder?> _schedule(
    int id,
    UpcomingReminder u,
    DateTime at,
    bool exact,
    String zone,
  ) async {
    for (final useExact in exact ? const [true, false] : const [false]) {
      try {
        await platform.schedule(
          id: id,
          title: u.title,
          body: u.body,
          at: at,
          exact: useExact,
          payload: payloadFor(u.todoId),
        );
        return ScheduledReminder(
          id: id,
          todoId: u.todoId,
          fireAt: u.fireAt,
          title: u.title,
          body: u.body,
          exact: useExact,
          zone: zone,
        );
      } catch (e) {
        debugPrint('[reminder] 排程失败（待办 ${u.todoId}，${u.fireAt}）：$e');
      }
    }
    return null;
  }

  static String _key(
    int todoId,
    String fireAt,
    String title,
    String body,
    bool exact,
    String zone,
  ) => [todoId, fireAt, exact, zone, title, body].join('\u0000');

  /// 触发时刻已到（无法解析的按已到：结算时一并交给 core，之后从记录里去掉）
  static bool _isDue(String fireAt, DateTime now) {
    final at = parseLocalDateTime(fireAt, DateTimeKind.generic);
    return at == null || !at.isAfter(now);
  }

  static Future<bool> _orFalse(Future<bool> Function() f) async {
    try {
      return await f();
    } catch (_) {
      return false;
    }
  }

  /// 串行执行（结算 / 重排、发测试通知、记"请求过权限"都读写同一份记录）
  Future<T> _locked<T>(Future<T> Function() f) {
    // 第一次用时才建链头：在调用方的 zone 里排队（测试的 FakeAsync 也能推进）
    final result = (_lock ?? Future<void>.value()).then((_) => f());
    _lock = result.then<void>((_) {}, onError: (_) {});
    return result;
  }

  // ------------------------------------------------------------------
  // 权限
  // ------------------------------------------------------------------

  /// 第一次有带提醒的待办时请求一次通知权限（不在启动时无条件弹框）
  Future<void> _maybeAskPermission() async {
    if (!askPermission || !_hasReminders || _disposed) return;
    final ask = await _locked(() async {
      final data = await store.load();
      if (data.permissionAsked) return false;
      await store.save(data.copyWith(permissionAsked: true));
      return true;
    });
    if (!ask) return;
    try {
      if (!await platform.notificationsEnabled()) {
        await platform.requestNotificationsPermission();
      }
    } catch (e) {
      debugPrint('[reminder] 请求通知权限失败：$e');
    }
  }

  Future<ReminderPermissions> permissions() async {
    await _init();
    return ReminderPermissions(
      notifications: await _orFalse(platform.notificationsEnabled),
      exactAlarms: await _orFalse(platform.canScheduleExact),
    );
  }

  /// 设置页「开启通知」：先请求；系统不再弹框（之前拒绝过，请求立刻返回）时打开本 App 的通知设置页。
  /// 返回当前是否允许（从设置页回来后由调用方重新查询）
  Future<bool> enableNotifications() async {
    await _init();
    final watch = Stopwatch()..start();
    final granted = await _orFalse(platform.requestNotificationsPermission);
    if (!granted && watch.elapsed < const Duration(milliseconds: 800)) {
      await platform.openNotificationSettings();
    }
    return granted;
  }

  /// 设置页「允许精确闹钟」：打开系统授权页，回来后按新的权限重排
  Future<bool> enableExactAlarms() async {
    await _init();
    final granted = await _orFalse(platform.requestExactAlarmPermission);
    await refresh();
    return granted;
  }

  /// 设置页「发送测试通知」：没有通知权限时先请求；返回是否发出
  Future<bool> sendTestNotification() async {
    await _init();
    if (!_initialized) return false;
    if (!await _orFalse(platform.notificationsEnabled) &&
        !await enableNotifications()) {
      return false;
    }
    final id = await _locked(() async {
      final data = await store.load();
      final ids = _IdAllocator(data.nextId, [
        for (final e in data.entries) e.id,
      ]);
      final id = ids.take();
      await store.save(data.copyWith(nextId: ids.next));
      return id;
    });
    await platform.show(
      id: id,
      title: '测试通知',
      body: '待办提醒会像这样出现在通知栏',
      payload: '',
    );
    return true;
  }

  void dispose() {
    _disposed = true;
    _debounceTimer?.cancel();
    _tick?.cancel();
  }
}

/// 通知 id 分配：从 `next` 起找没被占用的，到上限后从 1 重来
class _IdAllocator {
  _IdAllocator(this.next, Iterable<int> used) : _used = {...used};

  int next;
  final Set<int> _used;

  int take() {
    while (true) {
      final id = next < 1 || next > ReminderScheduler._maxId ? 1 : next;
      next = id >= ReminderScheduler._maxId ? 1 : id + 1;
      if (_used.add(id)) return id;
    }
  }
}
