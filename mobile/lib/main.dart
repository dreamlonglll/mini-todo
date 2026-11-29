// 启动：Rust 初始化 → 数据目录（getApplicationSupportDirectory）→ 打开数据库 → 界面；打开失败显示错误页。

import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import 'app.dart';
import 'data/rust_repository.dart';
import 'logic/todo_logic.dart';
import 'services/platform_services.dart';
import 'src/rust/api/app.dart';
import 'src/rust/frb_generated.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  try {
    await RustLib.init();
    final dir = await getApplicationSupportDirectory();
    await openDatabase(dataDir: dir.path);
  } catch (e) {
    runApp(StartupErrorApp(message: errorDetail(e)));
    return;
  }
  runApp(
    MiniTodoApp(
      repository: RustRepository(),
      services: DefaultPlatformServices(),
    ),
  );
}
