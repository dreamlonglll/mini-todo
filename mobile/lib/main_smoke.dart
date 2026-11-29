// 冒烟入口（只供打通验证，不是正式界面）：
//   flutter run -d 127.0.0.1:16416 -t lib/main_smoke.dart
// 依次：RustLib.init → 数据目录 → openDatabase → loadSnapshot → fetchHolidays（验证 rustls + 证书 + INTERNET 权限）。
// 每一步结果显示在屏幕上，同时 debugPrint 一行 `SMOKE ...`（logcat 里 tag 是 flutter）；core 的日志 tag 是 mini-todo。

import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import 'src/rust/api/app.dart';
import 'src/rust/api/calendar.dart';
import 'src/rust/api/todos.dart';
import 'src/rust/frb_generated.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  await RustLib.init();
  runApp(const SmokeApp());
}

class SmokeApp extends StatelessWidget {
  const SmokeApp({super.key});

  @override
  Widget build(BuildContext context) {
    return const MaterialApp(
      title: 'Mini Todo 冒烟',
      home: SmokePage(),
    );
  }
}

class SmokePage extends StatefulWidget {
  const SmokePage({super.key});

  @override
  State<SmokePage> createState() => _SmokePageState();
}

class _SmokePageState extends State<SmokePage> {
  final List<String> _lines = [];
  bool _done = false;

  @override
  void initState() {
    super.initState();
    _run();
  }

  void _log(String line) {
    debugPrint('SMOKE $line');
    if (mounted) setState(() => _lines.add(line));
  }

  Future<void> _step(String name, Future<String> Function() body) async {
    final watch = Stopwatch()..start();
    try {
      final result = await body();
      _log('OK   $name（${watch.elapsedMilliseconds}ms）：$result');
    } catch (e) {
      _log('FAIL $name（${watch.elapsedMilliseconds}ms）：$e');
    }
  }

  Future<void> _run() async {
    String? dataDir;
    await _step('数据目录', () async {
      dataDir = (await getApplicationSupportDirectory()).path;
      return dataDir!;
    });
    if (dataDir == null) return _finish();
    await _step('openDatabase', () async {
      final opened = await openDatabase(dataDir: dataDir!);
      return '打开前的结构版本 ${opened.schemaVersionAtOpen}';
    });
    await _step('loadSnapshot', () async {
      final snap = await loadSnapshot();
      final names = snap.lists.map((l) => l.name).join('、');
      return '清单 ${snap.lists.length} 个（$names），待办 ${snap.todos.length} 项，changeSeq ${snap.changeSeq}';
    });
    await _step('imagesDir', () async => imagesDir());
    await _step('lunarDays', () async {
      final days = lunarDays(start: '2026-02-17', count: 1);
      return '${days.first.date} ${days.first.text}（${days.first.fullText}）';
    });
    final year = DateTime.now().year;
    await _step('fetchHolidays($year)', () async {
      final days = await fetchHolidays(year: year);
      final off = days.where((d) => d.isOffDay).length;
      final first = days.isEmpty ? '-' : '${days.first.date} ${days.first.name}';
      return '${days.length} 天（放假 $off 天），第一条 $first';
    });
    _finish();
  }

  void _finish() {
    _log('DONE');
    if (mounted) setState(() => _done = true);
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: Text(_done ? '冒烟：完成' : '冒烟：运行中…')),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: [
          for (final line in _lines)
            Padding(
              padding: const EdgeInsets.only(bottom: 12),
              child: SelectableText(line),
            ),
        ],
      ),
    );
  }
}
