// 手机端与"另一台设备"（宿主机上用 PC 同一套 core 的 `rust/examples/peer.rs`）经测试 WebDAV 互相同步。
//
// 由 `integration_test/run_sync_interop.py` 编排（两次运行之间宿主机做检查与改动）：
//   phase 1：在临时数据目录里建清单 / 待办 / 子任务 / 图片 → 手动同步上传
//   （宿主机 peer：拉取并检查 → 改一条、删一条、建清单 → 上传）
//   phase 2：同一个数据目录手动同步 → 检查收到了宿主机的改动（含删除墓碑）→ 再做一组改动上传
//   （宿主机 peer：拉取并检查手机 phase 2 的改动）
//
// 手动运行（WebDAV 必须是测试用的；**绝不**指向真实的 WebDAV）：
//   flutter test integration_test/sync_interop_test.dart -d 127.0.0.1:16416 --no-uninstall \
//     --dart-define=SYNC_PHASE=1 --dart-define=WEBDAV_URL=http://10.0.2.2:18765/ \
//     --dart-define=WEBDAV_USER=mtsync --dart-define=WEBDAV_PASSWORD=<测试密码>
//
// 数据目录是 App 私有目录下的 `sync-e2e/`（phase 1 开始时清空），不碰 App 自己的 `data.db`。
// 记录按标题找，与 peer.rs 的常量一一对应。

import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:path_provider/path_provider.dart';

import 'package:mini_todo/src/rust/api/app.dart';
import 'package:mini_todo/src/rust/api/lists.dart';
import 'package:mini_todo/src/rust/api/models.dart';
import 'package:mini_todo/src/rust/api/sync.dart';
import 'package:mini_todo/src/rust/api/todos.dart';
import 'package:mini_todo/src/rust/frb_generated.dart';

const phase = String.fromEnvironment('SYNC_PHASE', defaultValue: '1');
const webdavUrl = String.fromEnvironment(
  'WEBDAV_URL',
  defaultValue: 'http://10.0.2.2:18765/',
);
const webdavUser = String.fromEnvironment('WEBDAV_USER', defaultValue: 'mtsync');
const webdavPassword = String.fromEnvironment('WEBDAV_PASSWORD');

// 与 rust/examples/peer.rs 一致
const listPhone = '手机清单';
const listPhoneRenamed = '手机清单（手机改名）';
const listPc = 'PC 清单';
const todoA = '手机待办 A';
const todoAEdited = '手机待办 A（PC 改过）';
const todoB = '手机待办 B';
const todoC = '手机待办 C';
const subA1 = '子任务 A1';
const subA1Edited = '子任务 A1（PC 改过）';
const subA2 = '子任务 A2';
const todoPc = 'PC 待办';
const subPc = 'PC 子任务';

/// 1×1 的 PNG
const _dotPng =
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==';

TodoForm _form({
  required String title,
  required int listId,
  String description = '',
  String color = '#F59E0B',
  int quadrant = 4,
}) => TodoForm(
  title: title,
  description: description,
  color: color,
  quadrant: quadrant,
  listId: listId,
  notifyBefore: 0,
  repeatEnabled: false,
  repeatType: 'daily',
  repeatInterval: 1,
  repeatWeekdays: Int32List(0),
  repeatMonthDay: 1,
);

String _describe(SyncOutcome o) {
  final r = o.report;
  return '${r.status.name}；待办 +${r.todosInserted} ~${r.todosUpdated} -${r.todosDeleted}；'
      '子任务 +${r.subtasksInserted} ~${r.subtasksUpdated} -${r.subtasksDeleted}；'
      '清单 +${r.listsInserted} ~${r.listsUpdated} -${r.listsDeleted}；跳过 ${r.recordsSkipped}；'
      '图片 ↑${r.imagesUploaded} ↓${r.imagesDownloaded}；localChanged=${o.localChanged} listsChanged=${o.listsChanged}';
}

Future<SyncOutcome> _sync(String label) async {
  final outcome = await runSync(kind: SyncKind.manual);
  // ignore: avoid_print
  print('SYNC_INTEROP $label：${_describe(outcome)}');
  return outcome;
}

TodoEntry? _find(Snapshot snap, String title) {
  for (final e in snap.todos) {
    if (e.todo.title == title) return e;
  }
  return null;
}

TodoList? _list(Snapshot snap, String name) {
  for (final l in snap.lists) {
    if (l.name == name) return l;
  }
  return null;
}

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(() async {
    if (webdavPassword.isEmpty) {
      fail('缺少 --dart-define=WEBDAV_PASSWORD（测试 WebDAV 的密码）');
    }
    await RustLib.init();
    final support = await getApplicationSupportDirectory();
    final dir = Directory('${support.path}/sync-e2e');
    if (phase == '1' && dir.existsSync()) {
      dir.deleteSync(recursive: true);
    }
    final opened = await openDatabase(dataDir: dir.path);
    // ignore: avoid_print
    print('SYNC_INTEROP 数据目录 ${dir.path}，打开前的结构版本 ${opened.schemaVersionAtOpen}');
    if (phase == '1') {
      expect(opened.schemaVersionAtOpen, 0, reason: 'phase 1 必须是全新的库');
    } else {
      expect(opened.schemaVersionAtOpen, greaterThan(0), reason: 'phase 2 沿用 phase 1 的库');
    }
  });

  if (phase == '1') {
    testWidgets('phase 1：手机端建清单 / 待办 / 子任务 / 图片并上传', (tester) async {
      final phoneList = await createList(name: listPhone);
      final image = await saveImage(bytes: base64Decode(_dotPng), ext: 'png');
      expect(File('${await imagesDir()}/$image').existsSync(), isTrue);

      final a = await createTodo(
        form: _form(
          title: todoA,
          listId: phoneList.id,
          color: '#EF4444',
          quadrant: 1,
          description: '手机上写的描述\n\n![dot.png](minitodo-image://$image)',
        ),
      );
      expect(a.repeatError, isNull);
      await createSubtask(parentId: a.todo.id, title: subA1, content: '**手机上写的** 子任务内容');
      final a2 = await createSubtask(parentId: a.todo.id, title: subA2);
      await updateSubtask(id: a2.id, completed: true);
      await createTodo(form: _form(title: todoB, listId: defaultListId()));
      await createTodo(form: _form(title: todoC, listId: phoneList.id));

      final before = await getSyncSettings();
      expect(before.deviceId, isNotEmpty);
      await saveSyncSettings(
        settings: SyncSettings(
          webdavUrl: webdavUrl,
          webdavUsername: webdavUser,
          webdavPassword: webdavPassword,
          hasPassword: false,
          autoSync: false,
          syncInterval: 15,
          deviceId: before.deviceId,
          clearPassword: false,
          syncPassphrase: '',
          hasSyncPassphrase: false,
          clearSyncPassphrase: false,
        ),
      );
      final saved = await getSyncSettings();
      expect(saved.hasPassword, isTrue);
      expect(saved.webdavPassword, isEmpty, reason: '明文密码不离开 core');
      expect(
        await testWebdavConnection(url: webdavUrl, username: webdavUser),
        isTrue,
        reason: '用已保存的密码测试连接',
      );

      final outcome = await _sync('phase 1 上传');
      expect(outcome.report.status, SyncStatus.pushed);
      expect(outcome.report.imagesUploaded, 1);
      expect((await getSyncSettings()).lastSyncAt, isNotNull);

      // 再同步一次：远端没变、本地没变
      final again = await _sync('phase 1 再同步');
      expect(again.report.status, SyncStatus.noChanges);
      expect(again.localChanged, isFalse);
    });
  } else {
    testWidgets('phase 2：收到宿主机的改动（含墓碑），再改一组上传', (tester) async {
      final pulled = await _sync('phase 2 拉取');
      expect(pulled.localChanged, isTrue);
      expect(pulled.listsChanged, isTrue, reason: '宿主机新建了清单');
      expect(pulled.report.todosDeleted, greaterThanOrEqualTo(1), reason: '待办 B 的墓碑');

      final snap = await loadSnapshot();
      final pcList = _list(snap, listPc);
      expect(pcList, isNotNull, reason: '宿主机新建的「$listPc」');
      expect(_find(snap, todoB), isNull, reason: '待办 B 已在宿主机删除（墓碑）');
      expect(_find(snap, todoA), isNull, reason: '待办 A 已改名');

      final a = _find(snap, todoAEdited);
      expect(a, isNotNull, reason: '待办 A 的新标题');
      expect(a!.todo.subtasks.map((s) => s.title).toList(), [subA1Edited, subA2]);
      expect(a.effectiveListId, _list(snap, listPhone)!.id);

      final pc = _find(snap, todoPc);
      expect(pc, isNotNull);
      expect(pc!.effectiveListId, pcList!.id);
      expect(pc.todo.subtasks.map((s) => s.title).toList(), [subPc]);
      expect(pc.todo.startTime, '2026-12-01 00:00:00');

      final c = _find(snap, todoC);
      expect(c, isNotNull);
      expect(c!.effectiveListId, pcList.id, reason: '待办 C 被宿主机移到了「$listPc」');

      // 手机端的第二组改动
      await deleteTodo(id: c.todo.id);
      final a2 = a.todo.subtasks.firstWhere((s) => s.title == subA2);
      await deleteSubtask(id: a2.id);
      await renameList(id: _list(snap, listPhone)!.id, name: listPhoneRenamed);
      await setTodoCompleted(id: pc.todo.id, completed: true);

      final pushed = await _sync('phase 2 上传');
      expect(pushed.report.status, anyOf(SyncStatus.pushed, SyncStatus.merged));

      final after = await loadSnapshot();
      expect(_find(after, todoC), isNull);
      expect(_list(after, listPhoneRenamed), isNotNull);
    });
  }
}
