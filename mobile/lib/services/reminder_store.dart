// 提醒排程的本机记录（设备本地，不同步）：排给系统的每条通知（自己分配的通知 id ↔ (待办, 触发时刻)）、
// 下一个可用的通知 id、是否已经请求过通知权限。
//
// 为什么要记：通知 id 只能是 32 位整数，待办 id 是时间型的（超过 32 位），只能自己分配并记住映射；
// 结算到期提醒时要知道"哪些 (待办, 触发时刻) 已经由系统弹过"（触发时刻已过、系统里已经不再挂着的）。

import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// 排给系统的一条通知
@immutable
class ScheduledReminder {
  const ScheduledReminder({
    required this.id,
    required this.todoId,
    required this.fireAt,
    required this.title,
    required this.body,
    required this.exact,
    required this.zone,
  });

  /// 通知 id（自己分配，1..2^31−1）
  final int id;
  final int todoId;

  /// core 给的触发时刻（规范格式，本机墙钟）
  final String fireAt;
  final String title;
  final String body;

  /// 是否按精确闹钟排的（精确闹钟权限变了要重排）
  final bool exact;

  /// 排程时的时区（时区变了要重排：同一个墙钟时刻对应的时间点变了）
  final String zone;

  Map<String, Object?> toJson() => {
    'id': id,
    'todoId': todoId,
    'fireAt': fireAt,
    'title': title,
    'body': body,
    'exact': exact,
    'zone': zone,
  };

  static ScheduledReminder? fromJson(Object? json) {
    if (json is! Map) return null;
    final id = json['id'], todoId = json['todoId'], fireAt = json['fireAt'];
    if (id is! int || todoId is! int || fireAt is! String) return null;
    return ScheduledReminder(
      id: id,
      todoId: todoId,
      fireAt: fireAt,
      title: json['title'] is String ? json['title'] as String : '',
      body: json['body'] is String ? json['body'] as String : '',
      exact: json['exact'] == true,
      zone: json['zone'] is String ? json['zone'] as String : '',
    );
  }
}

/// 本机记录的全部内容
@immutable
class ReminderStoreData {
  const ReminderStoreData({
    this.entries = const [],
    this.nextId = 1,
    this.permissionAsked = false,
  });

  final List<ScheduledReminder> entries;

  /// 下一个尝试分配的通知 id
  final int nextId;

  /// 是否已经（因为有了带提醒的待办）自动请求过一次通知权限
  final bool permissionAsked;

  ReminderStoreData copyWith({
    List<ScheduledReminder>? entries,
    int? nextId,
    bool? permissionAsked,
  }) => ReminderStoreData(
    entries: entries ?? this.entries,
    nextId: nextId ?? this.nextId,
    permissionAsked: permissionAsked ?? this.permissionAsked,
  );

  String encode() => jsonEncode({
    'version': 1,
    'nextId': nextId,
    'permissionAsked': permissionAsked,
    'entries': [for (final e in entries) e.toJson()],
  });

  /// 解析失败（格式坏了 / 版本不认识）时当作空记录：最坏情况是已经弹过的提醒在结算时再补弹一次
  static ReminderStoreData decode(String? text) {
    if (text == null || text.isEmpty) return const ReminderStoreData();
    try {
      final json = jsonDecode(text);
      if (json is! Map || json['version'] != 1) {
        return const ReminderStoreData();
      }
      final nextId = json['nextId'];
      final entries = json['entries'];
      return ReminderStoreData(
        entries: [
          if (entries is List)
            for (final e in entries) ?ScheduledReminder.fromJson(e),
        ],
        nextId: nextId is int && nextId > 0 ? nextId : 1,
        permissionAsked: json['permissionAsked'] == true,
      );
    } catch (_) {
      return const ReminderStoreData();
    }
  }
}

abstract class ReminderStore {
  Future<ReminderStoreData> load();

  Future<void> save(ReminderStoreData data);
}

/// shared_preferences 实现（App 私有数据，设备本地；卸载 / 清除数据时随之清空）
class PrefsReminderStore implements ReminderStore {
  PrefsReminderStore();

  static const String _key = 'mini_todo.reminders.v1';

  final SharedPreferencesAsync _prefs = SharedPreferencesAsync();

  @override
  Future<ReminderStoreData> load() async =>
      ReminderStoreData.decode(await _prefs.getString(_key));

  @override
  Future<void> save(ReminderStoreData data) =>
      _prefs.setString(_key, data.encode());
}

/// 内存实现（测试用）
class MemoryReminderStore implements ReminderStore {
  MemoryReminderStore([this.data = const ReminderStoreData()]);

  ReminderStoreData data;

  @override
  Future<ReminderStoreData> load() async => data;

  @override
  Future<void> save(ReminderStoreData data) async => this.data = data;
}
