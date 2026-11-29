// 设置页（PC `windows/settings/data.rs` 的「云同步」与「关于」的手机版）：WebDAV 地址 / 用户名 / 密码（已保存时显示占位、
// 留空保留；可清除）、测试连接、保存、立即同步、上次同步时间与结果；高级：端到端加密口令（留空保留 / 清除）、
// 「用云端覆盖本地」「用本地覆盖云端」（二次确认）；自动同步开关与间隔（改了立即保存，同 PC）；关于（版本）。文案照搬 PC。
// 每次保存成功后让 [AutoSyncController] 按新设置重建。「提醒」区（通知 / 精确闹钟权限、测试通知）在 reminder_settings.dart。

import 'dart:async';

import 'package:flutter/services.dart' show appBuildName;
import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../data/model_ext.dart';
import '../../data/repository.dart';
import '../../logic/datetime.dart';
import '../../logic/todo_logic.dart';
import '../../services/auto_sync.dart';
import '../../state/app_state.dart';
import '../editor/editor_widgets.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import '../home/sync_action.dart';
import '../theme.dart';
import 'reminder_settings.dart';

/// 版本号：构建时的 `--build-name`（发版由 mobile/scripts/build_release.py 按 pc-gpui 的版本号传入，与 PC 同一个版本号），
/// 没传时是 pubspec.yaml 的 version（开发构建）
String get appVersion => appBuildName ?? '开发版';

class SettingsPage extends StatefulWidget {
  const SettingsPage({super.key});

  @override
  State<SettingsPage> createState() => _SettingsPageState();
}

enum _SyncAction { sync, pull, push }

class _SettingsPageState extends State<SettingsPage> {
  late final AppState _state = context.read<AppState>();
  final TextEditingController _url = TextEditingController();
  final TextEditingController _user = TextEditingController();
  final TextEditingController _password = TextEditingController();
  final TextEditingController _passphrase = TextEditingController();
  SyncSettings? _settings;
  bool _loading = true;
  bool _saving = false;
  bool _testing = false;
  _SyncAction? _running;

  @override
  void initState() {
    super.initState();
    _url.addListener(_onUrlChanged);
    _load();
  }

  @override
  void dispose() {
    _url.dispose();
    _user.dispose();
    _password.dispose();
    _passphrase.dispose();
    super.dispose();
  }

  void _onUrlChanged() => setState(() {});

  Future<void> _load() async {
    try {
      final settings = await _state.repo.getSyncSettings();
      if (!mounted) return;
      setState(() {
        _apply(settings);
        _loading = false;
      });
    } catch (e) {
      if (!mounted) return;
      setState(() => _loading = false);
      showError(context, '读取同步设置失败', e);
    }
  }

  /// 输入框永远不回显已保存的密码 / 口令
  void _apply(SyncSettings settings) {
    _settings = settings;
    _url.text = settings.webdavUrl;
    _user.text = settings.webdavUsername;
    _password.clear();
    _passphrase.clear();
  }

  SyncSettings? _formSettings({
    bool clearPassword = false,
    bool clearPassphrase = false,
  }) => _settings?.copyWith(
    webdavUrl: _url.text,
    webdavUsername: _user.text,
    webdavPassword: clearPassword ? '' : _password.text,
    clearPassword: clearPassword,
    syncPassphrase: clearPassphrase ? '' : _passphrase.text,
    clearSyncPassphrase: clearPassphrase,
  );

  /// 保存整个表单 → 重新读取（刷新 hasPassword、清空密码框）→ 自动同步按新设置重建。返回是否保存成功
  Future<bool> _persist(
    String successText, {
    bool clearPassword = false,
    bool clearPassphrase = false,
  }) async {
    final settings = _formSettings(
      clearPassword: clearPassword,
      clearPassphrase: clearPassphrase,
    );
    if (settings == null || _saving) return false;
    final autoSync = context.read<AutoSyncController?>();
    setState(() => _saving = true);
    try {
      await _state.repo.saveSyncSettings(settings);
      unawaited(autoSync?.reload());
      final fresh = await _state.repo.getSyncSettings();
      if (!mounted) return true;
      setState(() => _apply(fresh));
      showMessage(context, successText, kind: MessageKind.success);
      return true;
    } catch (e) {
      if (mounted) showError(context, '保存同步设置失败', e);
      return false;
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  /// 自动同步开关 / 间隔：改了立即保存（连同表单里的其它内容，同 PC），失败改回去
  Future<void> _saveAutoSync({bool? enabled, int? interval}) async {
    final before = _settings;
    if (before == null || _saving) return;
    setState(
      () => _settings = before.copyWith(
        autoSync: enabled ?? before.autoSync,
        syncInterval: interval ?? before.syncInterval,
      ),
    );
    final text = switch (enabled) {
      true => '已开启自动同步',
      false => '已关闭自动同步',
      null => '同步间隔已保存',
    };
    if (!await _persist(text) && mounted) {
      setState(
        () => _settings = _settings?.copyWith(
          autoSync: before.autoSync,
          syncInterval: before.syncInterval,
        ),
      );
    }
  }

  Future<void> _clearPassword() async {
    final ok = await confirmDialog(
      context,
      title: '清除密码',
      message: '确定清除已保存的 WebDAV 密码吗？清除后需要重新输入密码才能同步。',
      confirmText: '清除',
      danger: true,
    );
    if (ok && mounted) await _persist('已清除保存的密码', clearPassword: true);
  }

  Future<void> _clearPassphrase() async {
    final ok = await confirmDialog(
      context,
      title: '清除加密口令',
      message:
          '确定清除已保存的端到端同步加密口令吗？如果云端数据目前处于加密状态，清除后将无法解密，除非先用此设备推送明文或重新输入原口令。',
      confirmText: '清除',
      danger: true,
    );
    if (ok && mounted) {
      await _persist('已清除加密口令', clearPassphrase: true);
    }
  }

  Future<void> _test() async {
    final url = _url.text.trim();
    if (url.isEmpty) {
      showMessage(context, '请输入 WebDAV 服务器地址', kind: MessageKind.warning);
      return;
    }
    if (_testing) return;
    setState(() => _testing = true);
    try {
      final password = _password.text;
      await _state.repo.testWebdavConnection(
        url,
        _user.text,
        password.isEmpty ? null : password,
      );
      if (mounted) showMessage(context, '连接成功', kind: MessageKind.success);
    } catch (e) {
      if (mounted) showError(context, '连接失败', e);
    } finally {
      if (mounted) setState(() => _testing = false);
    }
  }

  Future<void> _runSync(_SyncAction action) async {
    if (_url.text.trim().isEmpty) {
      showMessage(context, '请先配置 WebDAV 服务器', kind: MessageKind.warning);
      return;
    }
    if (_running != null) return;
    if (action != _SyncAction.sync) {
      final (title, message, confirm) = action == _SyncAction.pull
          ? (
              '用云端覆盖本地',
              '将让本地数据与云端完全一致：本地有而云端没有的待办和子任务会被删除，应用设置也会被云端覆盖（窗口位置等设备相关设置除外）。此操作无法撤销，建议先导出备份。确定继续吗？',
              '覆盖本地',
            )
          : (
              '用本地覆盖云端',
              '将让云端数据与本地完全一致：云端有而本地没有的待办和子任务会被删除，其它设备与云端服务下次同步时也会随之删除。此操作无法撤销。确定继续吗？',
              '覆盖云端',
            );
      final ok = await confirmDialog(
        context,
        title: title,
        message: message,
        confirmText: confirm,
        danger: true,
      );
      if (!ok || !mounted) return;
    }
    setState(() => _running = action);
    final (kind, failure) = switch (action) {
      _SyncAction.sync => (SyncKind.manual, '同步失败'),
      _SyncAction.pull => (SyncKind.forcePull, '用云端覆盖本地失败'),
      _SyncAction.push => (SyncKind.forcePush, '用本地覆盖云端失败'),
    };
    await runSyncWithFeedback(context, kind, failurePrefix: failure);
    if (!mounted) return;
    setState(() => _running = null);
    // 刷新"上次同步"
    try {
      final fresh = await _state.repo.getSyncSettings();
      if (mounted) setState(() => _settings = fresh);
    } catch (_) {}
  }

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    return Scaffold(
      appBar: AppBar(title: const Text('设置')),
      body: _loading
          ? const Center(child: CircularProgressIndicator())
          : ListView(
              padding: const EdgeInsets.fromLTRB(16, 8, 16, 32),
              children: [
                _sectionTitle('云同步 (WebDAV)', colors),
                _hint(
                  '通过 WebDAV 协议同步待办数据和图片：本地与云端的新增、修改、删除会自动合并，以较新的修改为准',
                  colors,
                ),
                const SizedBox(height: 12),
                ..._webdavForm(colors),
                const SizedBox(height: 8),
                _syncStatus(colors),
                const SizedBox(height: 24),
                // 「提醒」区（自带下边距；没有调度器时整块不占位）
                const ReminderSettingsSection(),
                _sectionTitle('高级', colors),
                const SizedBox(height: 8),
                ..._advanced(colors),
                const SizedBox(height: 24),
                _sectionTitle('关于', colors),
                ListTile(
                  contentPadding: EdgeInsets.zero,
                  title: const Text('版本'),
                  trailing: Text(
                    appVersion,
                    style: TextStyle(color: colors.textSecondary),
                  ),
                ),
                if ((_settings?.deviceId ?? '').isNotEmpty)
                  ListTile(
                    contentPadding: EdgeInsets.zero,
                    title: const Text('设备 ID'),
                    subtitle: Text(
                      _settings!.deviceId,
                      style: TextStyle(
                        fontSize: FontSizes.meta,
                        color: colors.textTertiary,
                      ),
                    ),
                  ),
              ],
            ),
    );
  }

  Widget _sectionTitle(String text, AppColors colors) => Padding(
    padding: const EdgeInsets.only(top: 8, bottom: 4),
    child: Text(
      text,
      style: TextStyle(
        fontSize: 15,
        fontWeight: FontWeight.w600,
        color: colors.textPrimary,
      ),
    ),
  );

  Widget _hint(String text, AppColors colors, {Color? color}) => Text(
    text,
    style: TextStyle(
      fontSize: FontSizes.meta,
      height: 1.5,
      color: color ?? colors.textTertiary,
    ),
  );

  List<Widget> _webdavForm(AppColors colors) {
    final settings = _settings;
    final hasPassword = settings?.hasPassword ?? false;
    final insecure = _url.text.trim().toLowerCase().startsWith('http://');
    return [
      FormItem(
        label: '服务器地址',
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            TextField(
              controller: _url,
              keyboardType: TextInputType.url,
              autocorrect: false,
              decoration: const InputDecoration(
                hintText: 'https://dav.example.com/mini-todo/',
              ),
            ),
            if (insecure)
              Padding(
                padding: const EdgeInsets.only(top: 6),
                child: _hint(
                  '当前地址使用 http://，账号密码与待办数据将以明文传输，建议改用 https://',
                  colors,
                  color: kWarning,
                ),
              ),
          ],
        ),
      ),
      FormItem(
        label: '用户名',
        child: TextField(
          controller: _user,
          autocorrect: false,
          decoration: const InputDecoration(hintText: '用户名'),
        ),
      ),
      FormItem(
        label: '密码',
        trailing: hasPassword
            ? TextButton(
                onPressed: _saving ? null : _clearPassword,
                child: const Text('清除已保存的密码'),
              )
            : null,
        child: TextField(
          controller: _password,
          obscureText: true,
          autocorrect: false,
          enableSuggestions: false,
          decoration: InputDecoration(
            hintText: hasPassword ? '已保存（留空则不修改）' : '密码',
          ),
        ),
      ),
      _hint('密码与加密口令保存在本机应用的私有数据里（未加密）', colors),
      const SizedBox(height: 12),
      Row(
        children: [
          Expanded(
            child: OutlinedButton.icon(
              onPressed: _testing ? null : _test,
              icon: const EpIcon(Ep.connection, size: 16),
              label: Text(_testing ? '测试中...' : '测试连接'),
            ),
          ),
          const SizedBox(width: 12),
          Expanded(
            child: FilledButton(
              onPressed: _saving ? null : () => _persist('同步设置已保存'),
              child: const Text('保存配置'),
            ),
          ),
        ],
      ),
      const SizedBox(height: 4),
      ..._autoSyncRows(colors),
      const SizedBox(height: 12),
      FilledButton.tonalIcon(
        onPressed: _running != null ? null : () => _runSync(_SyncAction.sync),
        icon: const EpIcon(Ep.refresh, size: 16),
        label: Text(_running == _SyncAction.sync ? '同步中...' : '立即同步'),
      ),
    ];
  }

  List<Widget> _autoSyncRows(AppColors colors) {
    final settings = _settings;
    if (settings == null) return const [];
    final interval = settings.syncInterval;
    final options = {...kSyncIntervals, interval}.toList()..sort();
    final background = backgroundSyncFrequency(interval).inMinutes;
    return [
      SwitchListTile(
        contentPadding: EdgeInsets.zero,
        title: const Text('自动同步'),
        subtitle: Text(
          '定时自动与云端合并同步',
          style: TextStyle(
            fontSize: FontSizes.meta,
            color: colors.textTertiary,
          ),
        ),
        value: settings.autoSync,
        onChanged: _saving ? null : (value) => _saveAutoSync(enabled: value),
      ),
      if (settings.autoSync) ...[
        ListTile(
          contentPadding: EdgeInsets.zero,
          title: const Text('同步间隔'),
          trailing: DropdownButton<int>(
            value: interval,
            underline: const SizedBox.shrink(),
            items: [
              for (final m in options)
                DropdownMenuItem(value: m, child: Text('$m 分钟')),
            ],
            onChanged: _saving
                ? null
                : (value) {
                    if (value != null && value != interval) {
                      _saveAutoSync(interval: value);
                    }
                  },
          ),
        ),
        _hint(
          '打开或回到 App、修改待办后也会同步；App 在后台时由系统安排，约每 $background 分钟一次'
          '（最短 15 分钟，省电模式或系统的后台限制下可能推迟）',
          colors,
        ),
      ],
    ];
  }

  Widget _syncStatus(AppColors colors) {
    final state = context.watch<AppState>();
    final lastAt = _settings?.lastSyncAt;
    final report = state.lastReport;
    final error = state.lastSyncError;
    final lines = <Widget>[
      _hint(
        lastAt == null || lastAt.isEmpty
            ? '尚未同步'
            : '上次同步: ${formatLastSync(lastAt)}',
        colors,
        color: colors.textSecondary,
      ),
      if (error != null)
        _hint('上次同步失败：$error', colors, color: kDanger)
      else if (report != null)
        _hint('上次结果：${describeSyncReport(report)}', colors),
    ];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        for (final line in lines)
          Padding(padding: const EdgeInsets.only(top: 4), child: line),
      ],
    );
  }

  List<Widget> _advanced(AppColors colors) {
    final hasPassphrase = _settings?.hasSyncPassphrase ?? false;
    return [
      FormItem(
        label: '端到端同步加密口令（可选）',
        trailing: hasPassphrase
            ? TextButton(
                onPressed: _saving ? null : _clearPassphrase,
                child: const Text('清除已保存的口令'),
              )
            : null,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            TextField(
              controller: _passphrase,
              obscureText: true,
              autocorrect: false,
              enableSuggestions: false,
              decoration: InputDecoration(
                hintText: hasPassphrase ? '已设置加密口令（留空则不修改）' : '留空表示不加密',
              ),
            ),
            const SizedBox(height: 6),
            _hint(
              '开启后同步文档在本地加密再上传（ChaCha20-Poly1305）；所有 PC 与云端服务必须使用相同口令，遗忘口令将无法解密云端数据',
              colors,
            ),
            const SizedBox(height: 8),
            Align(
              alignment: Alignment.centerLeft,
              child: OutlinedButton(
                onPressed: _saving ? null : () => _persist('同步设置已保存'),
                child: const Text('保存口令'),
              ),
            ),
          ],
        ),
      ),
      _hint('仅在两端数据出现异常时使用：会以一端为准整体覆盖另一端，被覆盖一端独有的数据将被删除', colors),
      const SizedBox(height: 8),
      Row(
        children: [
          Expanded(
            child: OutlinedButton(
              style: OutlinedButton.styleFrom(foregroundColor: kDanger),
              onPressed: _running != null
                  ? null
                  : () => _runSync(_SyncAction.pull),
              child: Text(_running == _SyncAction.pull ? '覆盖中...' : '用云端覆盖本地'),
            ),
          ),
          const SizedBox(width: 12),
          Expanded(
            child: OutlinedButton(
              style: OutlinedButton.styleFrom(foregroundColor: kDanger),
              onPressed: _running != null
                  ? null
                  : () => _runSync(_SyncAction.push),
              child: Text(_running == _SyncAction.push ? '覆盖中...' : '用本地覆盖云端'),
            ),
          ),
        ],
      ),
    ];
  }
}
