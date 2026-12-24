// 生成的 DTO 没有 copyWith：本地副本做乐观更新（排序、完成、移动）时用这里的扩展。

import 'dart:typed_data' show Int32List;

import 'package:flutter/foundation.dart' show listEquals;

import 'repository.dart';

/// 可空字段的 copyWith 需要区分"不改"与"改成 null"
class Nullable<T> {
  const Nullable(this.value);
  final T? value;
}

extension TodoCopy on Todo {
  Todo copyWith({
    String? title,
    Nullable<String>? description,
    String? color,
    int? quadrant,
    bool? completed,
    int? sortOrder,
    Nullable<int>? listId,
    List<SubTask>? subtasks,
  }) => Todo(
    id: id,
    title: title ?? this.title,
    description: description == null ? this.description : description.value,
    color: color ?? this.color,
    quadrant: quadrant ?? this.quadrant,
    notifyAt: notifyAt,
    notifyBefore: notifyBefore,
    notified: notified,
    completed: completed ?? this.completed,
    sortOrder: sortOrder ?? this.sortOrder,
    startTime: startTime,
    endTime: endTime,
    createdAt: createdAt,
    updatedAt: updatedAt,
    repeatEnabled: repeatEnabled,
    repeatType: repeatType,
    repeatInterval: repeatInterval,
    repeatWeekdays: repeatWeekdays,
    repeatMonthDay: repeatMonthDay,
    listId: listId == null ? this.listId : listId.value,
    listUpdatedAt: listUpdatedAt,
    sortUpdatedAt: sortUpdatedAt,
    remindUpdatedAt: remindUpdatedAt,
    subtasks: subtasks ?? this.subtasks,
  );

  /// 子任务完成数
  int get doneSubtasks => subtasks.where((s) => s.completed).length;
}

extension TodoFormCopy on TodoForm {
  /// 内容相同（生成的 `==` 对 `repeatWeekdays` 按引用比较，不能用）
  bool sameAs(TodoForm other) =>
      listEquals(repeatWeekdays, other.repeatWeekdays) &&
      _copy(repeatWeekdays: other.repeatWeekdays) == other;

  TodoForm withListId(int listId) => _copy(listId: listId);

  TodoForm _copy({int? listId, Int32List? repeatWeekdays}) => TodoForm(
    title: title,
    description: description,
    color: color,
    quadrant: quadrant,
    listId: listId ?? this.listId,
    notifyAt: notifyAt,
    notifyBefore: notifyBefore,
    startTime: startTime,
    endTime: endTime,
    repeatEnabled: repeatEnabled,
    repeatType: repeatType,
    repeatInterval: repeatInterval,
    repeatWeekdays: repeatWeekdays ?? this.repeatWeekdays,
    repeatMonthDay: repeatMonthDay,
  );
}

extension SubTaskCopy on SubTask {
  SubTask copyWith({
    String? title,
    Nullable<String>? content,
    bool? completed,
    int? sortOrder,
  }) => SubTask(
    id: id,
    parentId: parentId,
    title: title ?? this.title,
    content: content == null ? this.content : content.value,
    completed: completed ?? this.completed,
    sortOrder: sortOrder ?? this.sortOrder,
    createdAt: createdAt,
    updatedAt: updatedAt,
    sortUpdatedAt: sortUpdatedAt,
  );
}

extension SyncSettingsCopy on SyncSettings {
  SyncSettings copyWith({
    String? webdavUrl,
    String? webdavUsername,
    String? webdavPassword,
    bool? clearPassword,
    bool? autoSync,
    int? syncInterval,
    String? syncPassphrase,
    bool? clearSyncPassphrase,
  }) => SyncSettings(
    webdavUrl: webdavUrl ?? this.webdavUrl,
    webdavUsername: webdavUsername ?? this.webdavUsername,
    webdavPassword: webdavPassword ?? this.webdavPassword,
    hasPassword: hasPassword,
    autoSync: autoSync ?? this.autoSync,
    syncInterval: syncInterval ?? this.syncInterval,
    lastSyncAt: lastSyncAt,
    deviceId: deviceId,
    clearPassword: clearPassword ?? this.clearPassword,
    syncPassphrase: syncPassphrase ?? this.syncPassphrase,
    hasSyncPassphrase: hasSyncPassphrase,
    clearSyncPassphrase: clearSyncPassphrase ?? this.clearSyncPassphrase,
  );
}

/// 按 `sortOrder` 稳定排序（同序保持原顺序，同 PC `sort_by_key`）
List<T> stableSortBy<T>(List<T> items, int Function(T) key) {
  final indexed = items.asMap().entries.toList()
    ..sort((a, b) {
      final c = key(a.value).compareTo(key(b.value));
      return c != 0 ? c : a.key.compareTo(b.key);
    });
  return [for (final e in indexed) e.value];
}
