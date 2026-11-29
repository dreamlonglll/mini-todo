// Markdown 渲染、设置页、日历页。

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:mini_todo/data/repository.dart';
import 'package:mini_todo/logic/calendar_logic.dart';
import 'package:mini_todo/logic/datetime.dart';
import 'package:mini_todo/services/auto_sync.dart';
import 'package:mini_todo/ui/calendar/calendar_page.dart';
import 'package:mini_todo/ui/editor/editor_page.dart';
import 'package:mini_todo/ui/markdown/markdown_actions.dart';
import 'package:mini_todo/ui/markdown/markdown_view.dart';
import 'package:mini_todo/ui/settings/settings_page.dart';

import 'support/fake_repository.dart';
import 'support/test_app.dart';

/// 文字（含 RichText 里的片段）
Finder _richText(String text) => find.byWidgetPredicate(
  (w) => w is RichText && w.text.toPlainText().contains(text),
);

class _MarkdownHost extends StatelessWidget {
  const _MarkdownHost({required this.data});

  final String data;

  @override
  Widget build(BuildContext context) => Scaffold(
    body: SingleChildScrollView(
      child: MarkdownView(
        data: data,
        imagesDir: '',
        onTapLink: (href) => openMarkdownLink(context, href),
      ),
    ),
  );
}

void main() {
  group('Markdown', () {
    testWidgets('GFM：标题、粗体、删除线、任务清单、表格、代码块', (tester) async {
      final state = await loadedState(FakeRepository());
      await pumpPage(
        tester,
        state,
        const _MarkdownHost(
          data:
              '# 标题\n\n一段 **粗体** 和 ~~删除~~\n\n- [x] 已完成项\n- [ ] 未完成项\n\n'
              '| 名称 | 数量 |\n|:--|--:|\n| 苹果 | 3 |\n\n```\nlet a = 1;\n```\n\n> 引用',
        ),
      );
      expect(_richText('标题'), findsWidgets);
      expect(_richText('粗体'), findsWidgets);
      expect(_richText('已完成项'), findsOneWidget);
      expect(_richText('未完成项'), findsOneWidget);
      expect(_richText('苹果'), findsOneWidget);
      expect(find.byType(Table), findsOneWidget);
      expect(find.text('let a = 1;'), findsOneWidget);
      expect(_richText('引用'), findsOneWidget);
    });

    testWidgets('本机图片目录未知时显示 alt（去掉尺寸后缀）', (tester) async {
      final state = await loadedState(FakeRepository());
      await pumpPage(
        tester,
        state,
        const _MarkdownHost(data: '![截图|240](minitodo-image://a.png)'),
      );
      expect(find.text('截图'), findsOneWidget);
    });

    testWidgets('链接：http(s) 交给系统程序，白名单外拦截', (tester) async {
      final state = await loadedState(FakeRepository());
      final services = FakeServices();
      await pumpPage(
        tester,
        state,
        const _MarkdownHost(
          data: '[官网](https://example.com/a)\n\n[坏链接](javascript:alert(1))',
        ),
        services: services,
      );
      await tester.tapOnText(find.textRange.ofSubstring('官网'));
      await tester.pumpAndSettle();
      expect(services.opened.single.toString(), 'https://example.com/a');
      await tester.tapOnText(find.textRange.ofSubstring('坏链接'));
      await tester.pumpAndSettle();
      expect(services.opened.length, 1);
      expect(find.text('已拦截不支持的链接'), findsOneWidget);
    });
  });

  group('设置', () {
    testWidgets('已保存的密码显示占位、留空保留；http 提示明文风险', (tester) async {
      final repo = FakeRepository()
        ..syncSettings = const SyncSettings(
          webdavUrl: 'https://dav.example.com/',
          webdavUsername: 'bob',
          webdavPassword: '',
          hasPassword: true,
          autoSync: false,
          syncInterval: 15,
          lastSyncAt: '2026-11-28 21:05:00',
          deviceId: 'device-1',
          clearPassword: false,
          syncPassphrase: '',
          hasSyncPassphrase: false,
          clearSyncPassphrase: false,
        );
      final state = await loadedState(repo);
      await pumpPage(tester, state, const SettingsPage());
      expect(find.text('已保存（留空则不修改）'), findsOneWidget);
      expect(find.text('留空表示不加密'), findsOneWidget);
      expect(find.text('上次同步: 2026-11-28 21:05'), findsOneWidget);
      expect(find.text('清除已保存的密码'), findsOneWidget);
      expect(find.textContaining('明文传输'), findsNothing);

      await tester.enterText(
        find.byWidgetPredicate(
          (w) =>
              w is TextField &&
              w.decoration?.hintText == 'https://dav.example.com/mini-todo/',
        ),
        'http://192.168.1.2/dav/',
      );
      await tester.pumpAndSettle();
      expect(find.textContaining('明文传输'), findsOneWidget);

      await tester.tap(find.text('保存配置'));
      await tester.pumpAndSettle();
      final saved = repo.savedSettings!;
      expect(saved.webdavUrl, 'http://192.168.1.2/dav/');
      expect(saved.webdavPassword, '', reason: '留空 = 保留原密码');
      expect(saved.clearPassword, isFalse);
      expect(saved.deviceId, 'device-1');
      expect(find.text('同步设置已保存'), findsOneWidget);
    });

    testWidgets('自动同步：开关与间隔改了立即保存，自动同步按新设置重建；保存失败改回去', (tester) async {
      final repo = FakeRepository()
        ..syncSettings = const SyncSettings(
          webdavUrl: 'https://dav.example.com/',
          webdavUsername: 'bob',
          webdavPassword: '',
          hasPassword: true,
          autoSync: false,
          syncInterval: 15,
          deviceId: 'device-1',
          clearPassword: false,
          syncPassphrase: '',
          hasSyncPassphrase: false,
          clearSyncPassphrase: false,
        );
      final state = await loadedState(repo);
      final background = FakeBackground();
      final autoSync = AutoSyncController(state: state, background: background);
      await autoSync.start();
      await pumpPage(tester, state, const SettingsPage(), autoSync: autoSync);
      expect(find.text('同步间隔'), findsNothing);

      await tester.tap(find.text('自动同步'));
      await tester.pumpAndSettle();
      expect(repo.savedSettings!.autoSync, isTrue);
      expect(find.text('已开启自动同步'), findsOneWidget);
      expect(autoSync.enabled, isTrue);
      expect(background.calls.last, 'schedule 15');
      expect(repo.syncKinds, [SyncKind.auto], reason: '刚打开时立即同步一次');
      expect(find.text('同步间隔'), findsOneWidget);
      expect(find.textContaining('约每 15 分钟一次'), findsOneWidget);

      await tester.tap(find.text('15 分钟'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('60 分钟').last);
      await tester.pumpAndSettle();
      expect(repo.savedSettings!.syncInterval, 60);
      expect(background.calls.last, 'schedule 60');
      expect(find.textContaining('约每 60 分钟一次'), findsOneWidget);

      repo.failures['saveSyncSettings'] = '磁盘已满';
      await tester.tap(find.text('自动同步'));
      await tester.pumpAndSettle();
      expect(find.textContaining('保存同步设置失败'), findsOneWidget);
      final toggle = tester.widget<SwitchListTile>(find.byType(SwitchListTile));
      expect(toggle.value, isTrue, reason: '保存失败：开关改回去');
      expect(autoSync.enabled, isTrue);
      autoSync.dispose(); // 停掉前台定时器
    });

    testWidgets('用云端覆盖本地：二次确认后执行', (tester) async {
      final repo = FakeRepository()
        ..syncSettings = const SyncSettings(
          webdavUrl: 'https://dav.example.com/',
          webdavUsername: 'bob',
          webdavPassword: '',
          hasPassword: true,
          autoSync: false,
          syncInterval: 15,
          deviceId: 'device-1',
          clearPassword: false,
          syncPassphrase: '',
          hasSyncPassphrase: true,
          clearSyncPassphrase: false,
        );
      final state = await loadedState(repo);
      await pumpPage(tester, state, const SettingsPage());
      expect(find.text('已设置加密口令（留空则不修改）'), findsOneWidget);
      await tester.scrollUntilVisible(
        find.text('用云端覆盖本地'),
        200,
        scrollable: find.byType(Scrollable).first,
      );
      await tester.tap(find.text('用云端覆盖本地'));
      await tester.pumpAndSettle();
      expect(find.textContaining('本地有而云端没有的待办和子任务会被删除'), findsOneWidget);
      await tester.tap(find.text('取消'));
      await tester.pumpAndSettle();
      expect(repo.syncKinds, isEmpty);

      await tester.tap(find.text('用云端覆盖本地'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('覆盖本地'));
      await tester.pumpAndSettle();
      expect(repo.syncKinds, [SyncKind.forcePull]);
    });
  });

  group('日历', () {
    testWidgets('农历、节假日角标、当天的待办；新建预填那天 00:00', (tester) async {
      final repo =
          FakeRepository(
              lists: [makeList(1, '待办清单'), makeList(7, '工作', sortOrder: 1)],
              todos: [
                makeTodo(
                  1,
                  '国庆出游',
                  listId: 7,
                  startTime: '2026-10-01 09:00:00',
                  endTime: '2026-10-03 18:00:00',
                ),
                makeTodo(2, '别的日子', startTime: '2026-10-20 09:00:00'),
              ],
            )
            ..lunar = (start, count) {
              final first = parseLocalDateTime(start, DateTimeKind.start)!;
              return [
                for (var i = 0; i < count; i++)
                  LunarDay(
                    date: formatYmd(addDays(first, i)),
                    text: formatYmd(addDays(first, i)) == '2026-10-01'
                        ? '国庆节'
                        : '初${i % 9 + 1}',
                    kind: formatYmd(addDays(first, i)) == '2026-10-01'
                        ? LunarTextKind.festival
                        : LunarTextKind.lunar,
                    fullText: '二〇二六年八月廿一',
                  ),
              ];
            }
            ..holidays[2026] = const [
              HolidayInfo(date: '2026-10-01', name: '国庆节', isOffDay: true),
              HolidayInfo(date: '2026-10-10', name: '国庆节', isOffDay: false),
            ];
      final state = await loadedState(repo);
      await pumpPage(
        tester,
        state,
        CalendarPage(initialDay: DateTime(2026, 10, 2)),
      );
      expect(find.text('2026年10月'), findsOneWidget);
      expect(find.text('国庆节'), findsOneWidget);
      expect(find.text('休'), findsOneWidget);
      expect(find.text('班'), findsOneWidget);
      // 选中的 10-02 在国庆出游的范围里
      expect(find.text('10月2日 周五 · 二〇二六年八月廿一'), findsOneWidget);
      expect(find.text('国庆出游'), findsWidgets);
      expect(find.text('别的日子'), findsOneWidget, reason: '日历条');
      expect(find.text('工作'), findsOneWidget, reason: '当天待办旁显示所属清单');

      await tester.tap(find.byTooltip('在这一天新建待办'));
      await tester.pumpAndSettle();
      expect(find.byType(EditorPage), findsOneWidget);
      expect(find.text('2026-10-02'), findsOneWidget);
    });

    testWidgets('筛选恰好一个清单时新建到它', (tester) async {
      final repo = FakeRepository(
        lists: [makeList(1, '待办清单'), makeList(7, '工作', sortOrder: 1)],
      );
      final state = await loadedState(repo);
      state.toggleCalendarFilter(1);
      expect(state.calendarFilter, [7]);
      await pumpPage(
        tester,
        state,
        CalendarPage(initialDay: DateTime(2026, 11, 12)),
      );
      await tester.tap(find.byTooltip('在这一天新建待办'));
      await tester.pumpAndSettle();
      await tester.enterText(
        find.byWidgetPredicate(
          (w) => w is TextField && w.decoration?.hintText == '请输入待办标题',
        ),
        '日历上建的',
      );
      await tester.tap(find.text('创建'));
      await tester.pumpAndSettle();
      expect(repo.lastCreateForm!.listId, 7);
      expect(
        repo.lastCreateForm!.startTime,
        newTodoStartTime(DateTime(2026, 11, 12)),
      );
    });
  });
}
