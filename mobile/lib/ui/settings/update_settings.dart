// 设置页「关于」中的检查更新入口与应用内升级底部面板：
// - 列表行展示当前更新状态（检查更新 / 发现新版本 / 下载进度 / 安装包就绪 / 等待安装权限）
// - 升级底部面板展示目标版本、适配 ABI 与体积、Markdown 更新说明、下载进度条、SHA-256 校验状态、
//   未知来源安装权限引导，以及「前往发布页」手动下载兜底。

import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../logic/update_logic.dart';
import '../../services/app_updater.dart';
import '../../services/platform_services.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import '../markdown/markdown_actions.dart';
import '../markdown/markdown_view.dart';
import '../theme.dart';

/// 设置页「关于」里的版本与检查更新入口（无 [AppUpdateController] 时退回纯版本显示）
class UpdateAboutRows extends StatelessWidget {
  const UpdateAboutRows({super.key, required this.fallbackVersion});

  final String fallbackVersion;

  Future<void> _check(BuildContext context, AppUpdateController updater) async {
    HapticFeedback.selectionClick();
    if (updater.isBusyDownloadOrInstall) {
      await showUpdateSheet(context, updater);
      return;
    }
    final outcome = await updater.checkNow();
    if (!context.mounted) return;
    switch (outcome.status) {
      case UpdateCheckStatus.upToDate:
        showMessage(context, '当前已是最新版本', kind: MessageKind.success);
      case UpdateCheckStatus.updateAvailable:
        await showUpdateSheet(context, updater);
      case UpdateCheckStatus.busy:
        await showUpdateSheet(context, updater);
      case UpdateCheckStatus.failed:
        showError(context, '检查更新失败', outcome.error ?? '网络异常');
    }
  }

  @override
  Widget build(BuildContext context) {
    final updater = context.watch<AppUpdateController?>();
    final colors = AppColors.of(context);
    final versionText = updater?.currentVersionLabel ?? fallbackVersion;
    final update = updater?.availableUpdate;
    final hasUpdate = update != null;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ListTile(
          contentPadding: EdgeInsets.zero,
          title: const Text('版本'),
          trailing: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(versionText, style: TextStyle(color: colors.textSecondary)),
              if (hasUpdate) ...[
                const SizedBox(width: 8),
                Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 8,
                    vertical: 2,
                  ),
                  decoration: BoxDecoration(
                    color: colors.primarySoft,
                    borderRadius: BorderRadius.circular(Radii.pill),
                  ),
                  child: Text(
                    '新版本 ${formatVersionTag(update.release.version)}',
                    style: const TextStyle(
                      fontSize: FontSizes.small,
                      fontWeight: FontWeight.w600,
                      color: kPrimary,
                    ),
                  ),
                ),
              ],
            ],
          ),
          onTap: (updater != null && hasUpdate)
              ? () => showUpdateSheet(context, updater)
              : null,
        ),
        if (updater != null) ...[
          Divider(height: 1, color: colors.dividerSubtle),
          _UpdateActionTile(
            updater: updater,
            onCheck: () => _check(context, updater),
            onOpenSheet: () => showUpdateSheet(context, updater),
          ),
        ],
      ],
    );
  }
}

class _UpdateActionTile extends StatelessWidget {
  const _UpdateActionTile({
    required this.updater,
    required this.onCheck,
    required this.onOpenSheet,
  });

  final AppUpdateController updater;
  final VoidCallback onCheck;
  final VoidCallback onOpenSheet;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final update = updater.availableUpdate;

    if (updater.isDownloading) {
      final pct = updater.progress != null
          ? '${(updater.progress! * 100).round()}%'
          : '';
      return InkWell(
        onTap: onOpenSheet,
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 12),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                children: [
                  const Expanded(
                    child: Text(
                      '正在下载更新',
                      style: TextStyle(
                        fontSize: FontSizes.body,
                        fontWeight: FontWeight.w500,
                      ),
                    ),
                  ),
                  Text(
                    pct.isNotEmpty
                        ? '$pct · 查看'
                        : '${formatByteSize(updater.downloadedBytes)} · 查看',
                    style: const TextStyle(
                      fontSize: FontSizes.meta,
                      color: kPrimary,
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 8),
              ClipRRect(
                borderRadius: BorderRadius.circular(Radii.pill),
                child: LinearProgressIndicator(
                  value: updater.progress,
                  minHeight: 5,
                ),
              ),
            ],
          ),
        ),
      );
    }

    if (updater.isVerifying || updater.isInstalling) {
      final label = updater.isVerifying ? '正在校验安装包...' : '正在调起系统安装器...';
      return ListTile(
        contentPadding: EdgeInsets.zero,
        title: Text(label),
        trailing: const SizedBox(
          width: 16,
          height: 16,
          child: CircularProgressIndicator(strokeWidth: 2),
        ),
        onTap: onOpenSheet,
      );
    }

    if (update != null) {
      final tag = formatVersionTag(update.release.version);
      final (String subtitle, Color dotColor, String action) =
          updater.hasDownloadedApk
          ? updater.needsInstallPermission
                ? ('需要开启「安装未知应用」权限后继续', kWarning, '去授权')
                : ('安装包已校验就绪', kSuccess, '立即安装')
          : update.hasInstallableApk
          ? (
              '${update.matchedAbi ?? '通用包'} · '
                  '${formatByteSize(update.apkAsset!.size)}',
              kPrimary,
              '去升级',
            )
          : ('暂未提供适配本设备的 APK，可查看发布页', kWarning, '查看');
      return ListTile(
        contentPadding: EdgeInsets.zero,
        title: Text('升级到 $tag'),
        subtitle: Row(
          children: [
            Container(
              width: 7,
              height: 7,
              margin: const EdgeInsets.only(right: 6),
              decoration: BoxDecoration(
                color: dotColor,
                shape: BoxShape.circle,
              ),
            ),
            Expanded(
              child: Text(
                subtitle,
                style: TextStyle(
                  fontSize: FontSizes.meta,
                  color: colors.textSecondary,
                ),
              ),
            ),
          ],
        ),
        trailing: Text(
          action,
          style: const TextStyle(
            fontSize: FontSizes.meta,
            fontWeight: FontWeight.w500,
            color: kPrimary,
          ),
        ),
        onTap: onOpenSheet,
      );
    }

    final checking = updater.isChecking;
    return ListTile(
      contentPadding: EdgeInsets.zero,
      title: Text(checking ? '正在检查更新...' : '检查更新'),
      subtitle: updater.phase == UpdatePhase.upToDate
          ? Text(
              '当前已是最新版本',
              style: TextStyle(
                fontSize: FontSizes.meta,
                color: colors.textTertiary,
              ),
            )
          : null,
      trailing: checking
          ? const SizedBox(
              width: 16,
              height: 16,
              child: CircularProgressIndicator(strokeWidth: 2),
            )
          : const EpIcon(Ep.refresh, size: 16, color: kPrimary),
      onTap: checking ? null : onCheck,
    );
  }
}

/// 打开升级详情与下载安装底部面板
Future<void> showUpdateSheet(
  BuildContext context,
  AppUpdateController updater,
) {
  final services = context.read<PlatformServices>();
  return showModalBottomSheet<void>(
    context: context,
    isScrollControlled: true,
    useSafeArea: true,
    builder: (_) => _UpdateBottomSheet(updater: updater, services: services),
  );
}

class _UpdateBottomSheet extends StatelessWidget {
  const _UpdateBottomSheet({required this.updater, required this.services});

  final AppUpdateController updater;
  final PlatformServices services;

  Future<void> _openReleasePage(BuildContext context) async {
    final opened = await updater.openReleasePage(services);
    if (!opened && context.mounted) {
      showMessage(context, '无法打开发布页，请检查系统浏览器设置', kind: MessageKind.warning);
    }
  }

  Future<void> _openPermissionSettings(BuildContext context) async {
    final opened = await updater.openInstallPermissionSettings();
    if (!opened && context.mounted) {
      showMessage(
        context,
        '无法打开系统授权页，请前往系统设置允许 Mini Todo 安装未知应用',
        kind: MessageKind.warning,
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final maxHeight = MediaQuery.sizeOf(context).height * 0.82;

    return ListenableBuilder(
      listenable: updater,
      builder: (context, _) {
        final update = updater.availableUpdate;
        if (update == null) {
          return SafeArea(
            top: false,
            child: Padding(
              padding: const EdgeInsets.fromLTRB(20, 8, 20, 24),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  const Text('当前已是最新版本'),
                  const SizedBox(height: 16),
                  FilledButton(
                    onPressed: () => Navigator.of(context).pop(),
                    child: const Text('知道了'),
                  ),
                ],
              ),
            ),
          );
        }

        final tag = formatVersionTag(update.release.version);
        final apk = update.apkAsset;
        final metaParts = <String>[
          '当前 ${updater.currentVersionLabel}',
          if (update.matchedAbi != null) update.matchedAbi!,
          if (apk != null && apk.size > 0) formatByteSize(apk.size),
        ];

        return ConstrainedBox(
          constraints: BoxConstraints(maxHeight: maxHeight),
          child: SafeArea(
            top: false,
            child: Padding(
              padding: const EdgeInsets.fromLTRB(20, 4, 20, 20),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Row(
                    children: [
                      Container(
                        width: 40,
                        height: 40,
                        alignment: Alignment.center,
                        decoration: BoxDecoration(
                          color: colors.primarySoft,
                          borderRadius: BorderRadius.circular(Radii.lg),
                        ),
                        child: const EpIcon(
                          Ep.download,
                          size: 20,
                          color: kPrimary,
                        ),
                      ),
                      const SizedBox(width: 12),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              '发现新版本 $tag',
                              style: TextStyle(
                                fontSize: FontSizes.title,
                                fontWeight: FontWeight.w600,
                                color: colors.textPrimary,
                              ),
                            ),
                            const SizedBox(height: 2),
                            Text(
                              metaParts.join(' · '),
                              style: TextStyle(
                                fontSize: FontSizes.meta,
                                color: colors.textSecondary,
                              ),
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 14),
                  Flexible(
                    child: Container(
                      width: double.infinity,
                      padding: const EdgeInsets.all(12),
                      decoration: BoxDecoration(
                        color: colors.bgSecondary,
                        borderRadius: BorderRadius.circular(Radii.lg),
                        border: Border.all(
                          color: colors.dividerSubtle,
                          width: 0.8,
                        ),
                      ),
                      child: SingleChildScrollView(
                        child: update.release.body.isNotEmpty
                            ? MarkdownView(
                                data: update.release.body,
                                imagesDir: '',
                                onTapLink: (href) =>
                                    openMarkdownLink(context, href),
                              )
                            : Text(
                                '暂无更新说明',
                                style: TextStyle(
                                  fontSize: FontSizes.meta,
                                  color: colors.textTertiary,
                                ),
                              ),
                      ),
                    ),
                  ),
                  const SizedBox(height: 14),
                  _buildStatusBanner(context, colors, update),
                  _buildActions(context, update),
                ],
              ),
            ),
          ),
        );
      },
    );
  }

  Widget _buildStatusBanner(
    BuildContext context,
    AppColors colors,
    AvailableUpdate update,
  ) {
    if (updater.isDownloading) {
      final total = updater.totalBytes;
      final downloaded = updater.downloadedBytes;
      final pct = updater.progress != null
          ? '${(updater.progress! * 100).round()}%'
          : null;
      final sizeText = total > 0
          ? '${formatByteSize(downloaded)} / ${formatByteSize(total)}'
          : formatByteSize(downloaded);
      return Padding(
        padding: const EdgeInsets.only(bottom: 12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                Text(
                  pct != null ? '正在下载 $pct' : '正在下载...',
                  style: TextStyle(
                    fontSize: FontSizes.meta,
                    fontWeight: FontWeight.w500,
                    color: colors.textPrimary,
                  ),
                ),
                const Spacer(),
                Text(
                  sizeText,
                  style: TextStyle(
                    fontSize: FontSizes.meta,
                    color: colors.textSecondary,
                  ),
                ),
              ],
            ),
            const SizedBox(height: 8),
            ClipRRect(
              borderRadius: BorderRadius.circular(Radii.pill),
              child: LinearProgressIndicator(
                value: updater.progress,
                minHeight: 6,
              ),
            ),
          ],
        ),
      );
    }

    if (updater.isVerifying || updater.isInstalling) {
      final text = updater.isVerifying
          ? '正在校验安装包完整性（SHA-256）...'
          : '正在调起系统安装器...';
      return Padding(
        padding: const EdgeInsets.only(bottom: 12),
        child: Row(
          children: [
            const SizedBox(
              width: 16,
              height: 16,
              child: CircularProgressIndicator(strokeWidth: 2),
            ),
            const SizedBox(width: 10),
            Expanded(
              child: Text(
                text,
                style: TextStyle(
                  fontSize: FontSizes.meta,
                  color: colors.textSecondary,
                ),
              ),
            ),
          ],
        ),
      );
    }

    if (updater.phase == UpdatePhase.error && updater.errorMessage != null) {
      return _NoticeBanner(
        icon: Ep.warning,
        color: kDanger,
        text: updater.errorMessage!,
      );
    }

    if (!update.hasInstallableApk) {
      final abiText = update.deviceAbis.isEmpty
          ? ''
          : '（${update.deviceAbis.join(' / ')}）';
      return _NoticeBanner(
        icon: Ep.warning,
        color: kWarning,
        text: '当前版本暂未提供适配本设备$abiText的 Android 安装包，可前往 GitHub 发布页查看或稍后再试',
      );
    }

    if (updater.hasDownloadedApk && updater.needsInstallPermission) {
      return const _NoticeBanner(
        icon: Ep.warning,
        color: kWarning,
        text: '系统要求先允许 Mini Todo 安装未知应用；点击下方前往开启权限，返回后将自动继续安装',
      );
    }

    if (updater.hasDownloadedApk) {
      return const _NoticeBanner(
        icon: Ep.successFilled,
        color: kSuccess,
        text: '安装包已下载并通过 SHA-256 校验，点击下方按钮立即安装升级',
      );
    }

    return const SizedBox.shrink();
  }

  Widget _buildActions(BuildContext context, AvailableUpdate update) {
    if (updater.isDownloading) {
      return Row(
        children: [
          Expanded(
            child: OutlinedButton(
              onPressed: updater.cancelDownload,
              child: const Text('取消下载'),
            ),
          ),
          const SizedBox(width: 10),
          Expanded(
            child: FilledButton.tonal(
              onPressed: () => Navigator.of(context).pop(),
              child: const Text('后台下载'),
            ),
          ),
        ],
      );
    }

    if (updater.isVerifying || updater.isInstalling) {
      return FilledButton(
        onPressed: null,
        child: Text(updater.isVerifying ? '校验中...' : '启动安装中...'),
      );
    }

    if (!update.hasInstallableApk) {
      return Row(
        children: [
          Expanded(
            child: OutlinedButton(
              onPressed: () => Navigator.of(context).pop(),
              child: const Text('稍后再说'),
            ),
          ),
          const SizedBox(width: 10),
          Expanded(
            child: FilledButton(
              onPressed: () => _openReleasePage(context),
              child: const Text('前往发布页'),
            ),
          ),
        ],
      );
    }

    if (updater.hasDownloadedApk && updater.needsInstallPermission) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          FilledButton(
            onPressed: () => _openPermissionSettings(context),
            child: const Text('前往开启安装权限'),
          ),
          const SizedBox(height: 8),
          Row(
            children: [
              Expanded(
                child: OutlinedButton(
                  onPressed: () => _openReleasePage(context),
                  child: const Text('前往发布页'),
                ),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: OutlinedButton(
                  onPressed: () => unawaited(updater.installDownloaded()),
                  child: const Text('重试安装'),
                ),
              ),
            ],
          ),
        ],
      );
    }

    if (updater.hasDownloadedApk) {
      return Row(
        children: [
          Expanded(
            child: OutlinedButton(
              onPressed: () => _openReleasePage(context),
              child: const Text('前往发布页'),
            ),
          ),
          const SizedBox(width: 10),
          Expanded(
            child: FilledButton.icon(
              onPressed: () => unawaited(updater.installDownloaded()),
              icon: const EpIcon(Ep.download, size: 16, color: Colors.white),
              label: const Text('立即安装'),
            ),
          ),
        ],
      );
    }

    final retry = updater.phase == UpdatePhase.error;
    return Row(
      children: [
        Expanded(
          child: OutlinedButton(
            onPressed: () => _openReleasePage(context),
            child: const Text('前往发布页'),
          ),
        ),
        const SizedBox(width: 10),
        Expanded(
          child: FilledButton.icon(
            onPressed: () => unawaited(updater.downloadAndInstall()),
            icon: const EpIcon(Ep.download, size: 16, color: Colors.white),
            label: Text(retry ? '重试下载' : '下载并安装'),
          ),
        ),
      ],
    );
  }
}

class _NoticeBanner extends StatelessWidget {
  const _NoticeBanner({
    required this.icon,
    required this.color,
    required this.text,
  });

  final String icon;
  final Color color;
  final String text;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 12),
    child: Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
      decoration: BoxDecoration(
        color: color.withValues(alpha: 0.12),
        borderRadius: BorderRadius.circular(Radii.md),
        border: Border.all(color: color.withValues(alpha: 0.35), width: 0.8),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.only(top: 1),
            child: EpIcon(icon, size: 14, color: color),
          ),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              text,
              style: TextStyle(
                fontSize: FontSizes.meta,
                height: 1.45,
                color: color,
              ),
            ),
          ),
        ],
      ),
    ),
  );
}
