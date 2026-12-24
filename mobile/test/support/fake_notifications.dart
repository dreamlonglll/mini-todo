// 测试用的假通知平台：记录排程 / 立即弹出 / 取消，`fire(now)` 模拟系统到点弹出（从"挂着"移到"已显示"）。
// 插件的记录与系统闹钟分开记：`forceStop()` 模拟「强行停止」——闹钟没了、插件的记录还在。

import 'dart:async';

import 'package:mini_todo/services/notification_platform.dart';

class FakeScheduled {
  FakeScheduled({
    required this.id,
    required this.title,
    required this.body,
    required this.at,
    required this.exact,
    required this.payload,
  });

  final int id;
  final String title;
  final String body;
  final DateTime at;
  final bool exact;
  final String payload;
}

class FakeShown {
  FakeShown(this.id, this.title, this.body, this.payload);

  final int id;
  final String title;
  final String body;
  final String payload;

  @override
  String toString() => 'FakeShown($id, $title, $payload)';
}

class FakeNotificationPlatform implements NotificationPlatform {
  FakeNotificationPlatform({this.launchPayload});

  /// 冷启动时"点了哪条通知"（payload 与通知 id）
  String? launchPayload;
  int? launchId;
  void Function(NotificationTap tap)? onTap;

  /// App 运行中点了一条通知
  void tap(String? payload, {int? id}) =>
      onTap!(NotificationTap(id: id, payload: payload));
  String zone = 'Asia/Shanghai';
  bool enabled = true;
  bool exactAllowed = true;

  /// 请求通知权限时用户的选择
  bool grantOnRequest = true;

  /// 打开精确闹钟授权页后用户的选择
  bool grantExactOnRequest = true;

  int initializeCalls = 0;
  int permissionRequests = 0;
  int settingsOpened = 0;
  int exactRequests = 0;

  /// 插件的记录（[pendingIds] 读的就是它）：排上时记下，弹出 / 取消时删掉
  final Map<int, FakeScheduled> pending = {};

  /// 系统里真正挂着的闹钟（通知 id；同一个 id 再排是替换）
  final Set<int> alarms = {};

  /// 每次排程调用的通知 id
  final List<int> scheduleCalls = [];

  /// 系统到点弹出的
  final List<FakeScheduled> fired = [];

  /// 通知栏里显示着的（通知 id）
  final Set<int> tray = {};

  /// 立即弹出的（补弹、测试通知）
  final List<FakeShown> shown = [];
  final List<int> cancelled = [];

  /// 排程时抛出的错误（`exact` → 只有精确闹钟失败）
  Object? Function(bool exact)? scheduleError;

  /// 给出时排程要等它完成才返回（模拟很慢的平台调用）
  Completer<void>? scheduleGate;

  /// 系统到点：触发时刻 <= now 的定时通知弹出
  void fire(DateTime now) {
    final due = pending.values
        .where((p) => alarms.contains(p.id) && !p.at.isAfter(now))
        .toList();
    for (final p in due) {
      pending.remove(p.id);
      alarms.remove(p.id);
      fired.add(p);
      tray.add(p.id);
    }
  }

  /// 用户在系统设置里「强行停止」：系统闹钟全部清掉，插件的记录不变（之后测试里另建一个调度器 = 重新打开 App）
  void forceStop() => alarms.clear();

  @override
  Future<NotificationTap?> initialize(
    void Function(NotificationTap tap) onTap,
  ) async {
    initializeCalls++;
    this.onTap = onTap;
    final payload = launchPayload;
    return payload == null
        ? null
        : NotificationTap(id: launchId, payload: payload);
  }

  @override
  String get timeZone => zone;

  @override
  Future<Set<int>> pendingIds() async => pending.keys.toSet();

  @override
  Future<void> schedule({
    required int id,
    required String title,
    required String body,
    required DateTime at,
    required bool exact,
    required String payload,
  }) async {
    scheduleCalls.add(id);
    await scheduleGate?.future;
    final error = scheduleError?.call(exact);
    if (error != null) throw error;
    alarms.add(id);
    pending[id] = FakeScheduled(
      id: id,
      title: title,
      body: body,
      at: at,
      exact: exact,
      payload: payload,
    );
  }

  @override
  Future<void> show({
    required int id,
    required String title,
    required String body,
    required String payload,
  }) async {
    shown.add(FakeShown(id, title, body, payload));
    tray.add(id);
  }

  @override
  Future<void> cancel(int id) async {
    cancelled.add(id);
    pending.remove(id);
    alarms.remove(id);
    tray.remove(id);
  }

  @override
  Future<bool> notificationsEnabled() async => enabled;

  @override
  Future<bool> requestNotificationsPermission() async {
    permissionRequests++;
    if (grantOnRequest) enabled = true;
    return enabled;
  }

  @override
  Future<void> openNotificationSettings() async => settingsOpened++;

  @override
  Future<bool> canScheduleExact() async => exactAllowed;

  @override
  Future<bool> requestExactAlarmPermission() async {
    exactRequests++;
    if (grantExactOnRequest) exactAllowed = true;
    return exactAllowed;
  }
}
