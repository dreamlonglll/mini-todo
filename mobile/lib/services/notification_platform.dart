// 系统通知能力的抽象：[ReminderScheduler] 只经这一层用 flutter_local_notifications，测试换成假的实现。
//
// Android 上：定时通知 = AlarmManager（插件在 SharedPreferences 里记着排过的通知，开机 / 升级后由它的
// ScheduledNotificationBootReceiver 重新排；到点由 ScheduledNotificationReceiver 弹出——App 进程不在也行，
// 系统会为这个广播拉起进程）。`am force-stop`（设置里的「强行停止」）会清掉闹钟，这是系统行为；插件的记录不会跟着清，
// 所以重新打开 App 后 [ReminderScheduler] 的第一次重排会全部重新交给系统一遍。
//
// iOS 上：定时通知 = UNUserNotificationCenter 的日历触发器，由系统按时弹出（App 不在也行），没有"精确闹钟"权限
// 一说；一个 App 最多挂 64 条（[ReminderScheduler.maxScheduled] 是 60）。前台显示与点击回调靠
// ios/Runner/AppDelegate.swift 设的 UNUserNotificationCenter 代理。

import 'dart:ui' show Color;

import 'package:flutter/foundation.dart';
import 'package:flutter_local_notifications/flutter_local_notifications.dart';
import 'package:flutter_timezone/flutter_timezone.dart';
import 'package:timezone/data/latest_all.dart' as tz_data;
import 'package:timezone/timezone.dart' as tz;

/// 点了一条通知
@immutable
class NotificationTap {
  const NotificationTap({this.id, this.payload});

  /// 通知 id。同一次点击可能被报告两次（MuMu 实测：进程被杀、任务还在最近任务里时点通知，系统先按任务原来的
  /// 启动 Intent 重建 Activity、再用 onNewIntent 送来通知的 Intent——插件既回调一次、"启动详情"里又有一次），按它去重
  final int? id;
  final String? payload;
}

abstract class NotificationPlatform {
  /// 初始化：时区、通知渠道、点击回调。返回"点了哪条通知把 App 启动起来的"那一次（不是被通知拉起时为 null）。
  /// App 已在运行时点通知走 `onTap`
  Future<NotificationTap?> initialize(void Function(NotificationTap tap) onTap);

  /// 排程用的时区（IANA 名称）；时区变了要重排
  String get timeZone;

  /// 排过、还没弹出的定时通知 id。Android 上是插件自己的记录（到点弹出后就不在了），不是系统闹钟的真实情况：
  /// 「强行停止」后闹钟没了、记录还在
  Future<Set<int>> pendingIds();

  /// 定时通知；`at` 是本机墙钟时刻，必须在将来。同一个 id 再排是替换原来那条，不会变成两条
  Future<void> schedule({
    required int id,
    required String title,
    required String body,
    required DateTime at,
    required bool exact,
    required String payload,
  });

  /// 立即弹一条
  Future<void> show({
    required int id,
    required String title,
    required String body,
    required String payload,
  });

  /// 取消一条（没到点的定时通知；已经显示的同 id 通知也会被移除）
  Future<void> cancel(int id);

  /// 系统设置里是否允许本 App 发通知（Android 13+ 即 POST_NOTIFICATIONS 权限）
  Future<bool> notificationsEnabled();

  /// 请求通知权限（Android 13+ 弹系统授权框；被拒绝两次后系统不再弹框、直接返回 false）。返回是否允许
  Future<bool> requestNotificationsPermission();

  /// 打开本 App 的系统通知设置页
  Future<void> openNotificationSettings();

  /// 是否可以排精确闹钟（SCHEDULE_EXACT_ALARM；Android 14 起新装默认不允许）
  Future<bool> canScheduleExact();

  /// 打开系统的「闹钟和提醒」授权页；返回回来后是否已允许
  Future<bool> requestExactAlarmPermission();
}

/// flutter_local_notifications 实现
class LocalNotificationsPlatform implements NotificationPlatform {
  LocalNotificationsPlatform();

  /// 通知渠道（用户可在系统设置里按渠道调整）
  static const AndroidNotificationChannel channel = AndroidNotificationChannel(
    'reminders',
    '待办提醒',
    description: '待办事项到点（含提前提醒、重复提醒）时的通知',
    importance: Importance.high,
  );

  /// 小图标：`android/app/src/main/res/drawable/ic_notification.xml`（单色铃铛，release 里由 res/raw/keep.xml 保留）
  static const String _icon = 'ic_notification';

  final FlutterLocalNotificationsPlugin _plugin =
      FlutterLocalNotificationsPlugin();
  tz.Location _location = tz.UTC;

  AndroidFlutterLocalNotificationsPlugin? get _android => _plugin
      .resolvePlatformSpecificImplementation<
        AndroidFlutterLocalNotificationsPlugin
      >();

  IOSFlutterLocalNotificationsPlugin? get _ios => _plugin
      .resolvePlatformSpecificImplementation<
        IOSFlutterLocalNotificationsPlugin
      >();

  @override
  String get timeZone => _location.name;

  @override
  Future<NotificationTap?> initialize(
    void Function(NotificationTap tap) onTap,
  ) async {
    tz_data.initializeTimeZones();
    _location = await _localLocation();
    tz.setLocalLocation(_location);
    debugPrint('[reminder] 时区 ${_location.name}');
    await _plugin.initialize(
      settings: const InitializationSettings(
        android: AndroidInitializationSettings(_icon),
        // iOS：初始化时不弹授权框（插件默认会弹），同 Android 13+ 一样等第一次有带提醒的待办时再请求
        // （[ReminderScheduler] 的 _maybeAskPermission）。缺了这一项插件在 iOS 上直接抛错
        iOS: DarwinInitializationSettings(
          requestAlertPermission: false,
          requestSoundPermission: false,
          requestBadgePermission: false,
        ),
      ),
      onDidReceiveNotificationResponse: (response) =>
          onTap(NotificationTap(id: response.id, payload: response.payload)),
    );
    await _android?.createNotificationChannel(channel);
    final launch = await _plugin.getNotificationAppLaunchDetails();
    final response = launch?.notificationResponse;
    if (launch == null ||
        !launch.didNotificationLaunchApp ||
        response == null) {
      return null;
    }
    return NotificationTap(id: response.id, payload: response.payload);
  }

  /// 系统时区；名字在时区库里找不到时（极少见）按当前 UTC 偏移找一个同偏移的地区，再不行用 UTC
  /// （UTC 下排的是同一个时间点，只是系统改时区后不会跟着变，回到 App 时会重排）
  static Future<tz.Location> _localLocation() async {
    try {
      final info = await FlutterTimezone.getLocalTimezone();
      return tz.getLocation(info.identifier);
    } catch (e) {
      debugPrint('[reminder] 读取系统时区失败：$e');
    }
    final offset = DateTime.now().timeZoneOffset;
    for (final name in [
      'Asia/Shanghai',
      ...tz.timeZoneDatabase.locations.keys,
    ]) {
      final location = tz.timeZoneDatabase.locations[name];
      if (location != null && location.currentTimeZone.offset == offset) {
        return location;
      }
    }
    return tz.UTC;
  }

  static NotificationDetails _details(String body) => NotificationDetails(
    android: AndroidNotificationDetails(
      channel.id,
      channel.name,
      channelDescription: channel.description,
      importance: Importance.high,
      priority: Priority.high,
      category: AndroidNotificationCategory.reminder,
      color: const Color(0xFF409EFF),
      // 描述可能很长：展开后显示全文
      styleInformation: BigTextStyleInformation(body),
    ),
    // App 在前台时也显示横幅、进通知中心、响铃（不改角标）
    iOS: const DarwinNotificationDetails(
      presentBanner: true,
      presentList: true,
      presentSound: true,
      presentBadge: false,
    ),
  );

  @override
  Future<Set<int>> pendingIds() async => {
    for (final p in await _plugin.pendingNotificationRequests()) p.id,
  };

  @override
  Future<void> schedule({
    required int id,
    required String title,
    required String body,
    required DateTime at,
    required bool exact,
    required String payload,
  }) => _plugin.zonedSchedule(
    id: id,
    scheduledDate: tz.TZDateTime.from(at, _location),
    notificationDetails: _details(body),
    androidScheduleMode: exact
        ? AndroidScheduleMode.exactAllowWhileIdle
        : AndroidScheduleMode.inexactAllowWhileIdle,
    title: title,
    body: body,
    payload: payload,
  );

  @override
  Future<void> show({
    required int id,
    required String title,
    required String body,
    required String payload,
  }) => _plugin.show(
    id: id,
    title: title,
    body: body,
    notificationDetails: _details(body),
    payload: payload,
  );

  @override
  Future<void> cancel(int id) => _plugin.cancel(id: id);

  @override
  Future<bool> notificationsEnabled() async {
    final ios = _ios;
    if (ios != null) return (await ios.checkPermissions())?.isEnabled ?? false;
    return await _android?.areNotificationsEnabled() ?? true;
  }

  /// iOS：只在还没决定过时弹系统授权框；拒绝过之后立刻返回 false（调用方随后打开设置页）
  @override
  Future<bool> requestNotificationsPermission() async {
    final ios = _ios;
    if (ios != null) {
      return await ios.requestPermissions(alert: true, sound: true) ?? false;
    }
    return await _android?.requestNotificationsPermission() ?? true;
  }

  @override
  Future<void> openNotificationSettings() async {
    final ios = _ios;
    if (ios != null) {
      await ios.openAppNotificationSettings();
      return;
    }
    await _android?.openAppNotificationSettings();
  }

  /// iOS 的定时通知本来就按时弹出，没有"精确闹钟"权限
  @override
  Future<bool> canScheduleExact() async {
    if (_ios != null) return true;
    return await _android?.canScheduleExactNotifications() ?? false;
  }

  @override
  Future<bool> requestExactAlarmPermission() async {
    if (_ios != null) return true;
    return await _android?.requestExactAlarmsPermission() ?? false;
  }
}
