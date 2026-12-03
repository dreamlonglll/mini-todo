// 应用更新的纯逻辑（无 Flutter）：版本比较（与 PC `util/version.rs` 一致）、GitHub Release 列表解析与
// 手机版 Release 挑选、按设备 ABI 选择 Android APK、SHA256SUMS.txt 校验和解析、URL 安全白名单与字节大小格式化。
//
// 手机版与 PC 分开发布：手机版 tag 是 `mobile-v<版本>`（只有 APK，发布时不标 Latest），PC 是 `v<版本>`（GitHub 的 Latest
// 留给 PC，PC 的更新检查只看 `/releases/latest`）。所以手机版不能用 `/releases/latest`，而是列出最近的 Release，
// 在带 APK 的正式版里取版本号最大的（3.2.1 及以前是 PC 与手机同一个 `v*` tag，这些 Release 也带 APK，一并参与比较）。

import 'dart:convert';

/// 版本检查与发版仓库（与 PC `state.rs` 一致）
const String kGithubOwner = 'dreamlonglll';
const String kGithubRepo = 'mini-todo';

/// 最近的 Release 列表（按创建时间从新到旧；一页 30 个足够覆盖两次手机版发布之间的 PC 版本）
const String kReleasesApiUrl =
    'https://api.github.com/repos/$kGithubOwner/$kGithubRepo/releases?per_page=30';
const String kReleasesPageUrl =
    'https://github.com/$kGithubOwner/$kGithubRepo/releases';

/// 手机版 Release 的 tag 前缀（`mobile-v3.2.2`，见 `.github/workflows/release-mobile.yml`）
const String kMobileTagPrefix = 'mobile-';

/// 发版脚本已知的 Android ABI 列表（`mobile/scripts/build_release.py`）
const Set<String> kKnownAndroidAbis = {
  'arm64-v8a',
  'armeabi-v7a',
  'x86_64',
  'x86',
};

final RegExp _safeApkNameRe = RegExp(r'^[A-Za-z0-9._-]+\.apk$');
final RegExp _sha256HexRe = RegExp(r'^[0-9a-fA-F]{64}$');

/// 版本号比较（与 PC `pc-gpui/crates/app/src/util/version.rs` 的 `compare_versions` 一致）：
/// - 去掉前导 `v` / `V`，忽略 `+` 之后的构建元数据
/// - 核心段按 `.` 逐段数值比较（非数字段按 0）
/// - 预发布号按 semver 排序：无预发布 > 有预发布（`3.2.0-pre < 3.2.0`）；两边都有预发布时逐段比较
///   （纯数字按数值，数字 < 字母，字符串按字典序，前缀相同短的小）
/// 返回 `-1`（a < b）、`0`（a == b）、`1`（a > b）。
int compareVersions(String a, String b) {
  (List<int>, String?) split(String raw) {
    var v = raw.trim();
    if (v.startsWith('v') || v.startsWith('V')) {
      v = v.substring(1);
    }
    final plus = v.indexOf('+');
    if (plus >= 0) v = v.substring(0, plus);
    final dash = v.indexOf('-');
    final core = dash >= 0 ? v.substring(0, dash) : v;
    final pre = dash >= 0 ? v.substring(dash + 1) : null;
    final nums = core
        .split('.')
        .map((p) => int.tryParse(p.trim()) ?? 0)
        .toList();
    return (nums, pre);
  }

  final (na, pa) = split(a);
  final (nb, pb) = split(b);
  final len = na.length > nb.length ? na.length : nb.length;
  for (var i = 0; i < len; i++) {
    final x = i < na.length ? na[i] : 0;
    final y = i < nb.length ? nb[i] : 0;
    if (x != y) return x < y ? -1 : 1;
  }
  if (pa == null && pb == null) return 0;
  if (pa == null) return 1;
  if (pb == null) return -1;
  return _comparePrerelease(pa, pb);
}

int _comparePrerelease(String a, String b) {
  final ia = a.split('.');
  final ib = b.split('.');
  final minLen = ia.length < ib.length ? ia.length : ib.length;
  for (var i = 0; i < minLen; i++) {
    final x = ia[i];
    final y = ib[i];
    final nx = int.tryParse(x);
    final ny = int.tryParse(y);
    final int ord;
    if (nx != null && ny != null) {
      ord = nx.compareTo(ny);
    } else if (nx != null) {
      ord = -1;
    } else if (ny != null) {
      ord = 1;
    } else {
      ord = x.compareTo(y);
    }
    if (ord != 0) return ord < 0 ? -1 : 1;
  }
  if (ia.length == ib.length) return 0;
  return ia.length < ib.length ? -1 : 1;
}

/// 是否为开发构建版本号（空、`0.0.0` 等所有数字段都是 0）
bool isDevVersion(String? version) {
  if (version == null) return true;
  var v = version.trim();
  if (v.isEmpty) return true;
  if (v.startsWith('v') || v.startsWith('V')) v = v.substring(1);
  final plus = v.indexOf('+');
  if (plus >= 0) v = v.substring(0, plus);
  final dash = v.indexOf('-');
  final core = dash >= 0 ? v.substring(0, dash) : v;
  final parts = core.split('.');
  return parts.every((p) => (int.tryParse(p.trim()) ?? 0) == 0);
}

/// 统一展示带 `v` 前缀的版本号（如 `3.2.1` → `v3.2.1`，`v3.2.1` 保持不变）
String formatVersionTag(String version) {
  final v = version.trim();
  if (v.isEmpty) return v;
  return (v.startsWith('v') || v.startsWith('V')) ? 'v${v.substring(1)}' : 'v$v';
}

/// 文件名是否安全（仅限单层文件名，避免路径穿越）
bool isSafeApkFileName(String name) =>
    _safeApkNameRe.hasMatch(name) && !name.contains('..');

/// 是否为可信任的 GitHub 更新请求地址（默认仅放行 HTTPS + GitHub 官方域）
bool isTrustedGithubUri(Uri uri, {bool allowInsecureLocalhost = false}) {
  if (allowInsecureLocalhost &&
      uri.scheme == 'http' &&
      (uri.host == '127.0.0.1' || uri.host == 'localhost')) {
    return true;
  }
  if (uri.scheme != 'https') return false;
  final host = uri.host.toLowerCase();
  return host == 'github.com' ||
      host == 'api.github.com' ||
      host == 'githubusercontent.com' ||
      host.endsWith('.githubusercontent.com');
}

/// 重定向后的下载地址是否满足传输安全要求（禁止 HTTPS 降级到 HTTP）
bool isSafeDownloadRedirectUri(Uri uri, {bool allowInsecureLocalhost = false}) {
  if (uri.scheme == 'https') return uri.host.isNotEmpty;
  if (allowInsecureLocalhost &&
      uri.scheme == 'http' &&
      (uri.host == '127.0.0.1' || uri.host == 'localhost')) {
    return true;
  }
  return false;
}

/// GitHub Release 中的单个资产
class ReleaseAsset {
  const ReleaseAsset({
    required this.name,
    required this.downloadUrl,
    required this.size,
    this.digest,
  });

  final String name;
  final String downloadUrl;
  final int size;

  /// GitHub REST API 可选返回的摘要字段（如 `"sha256:<64位hex>"`）
  final String? digest;
}

/// GitHub Release 元数据
class ReleaseInfo {
  const ReleaseInfo({
    required this.tagName,
    required this.htmlUrl,
    required this.body,
    required this.assets,
    this.publishedAt,
  });

  final String tagName;
  final String htmlUrl;
  final String body;
  final List<ReleaseAsset> assets;
  final String? publishedAt;

  /// 版本号（去掉手机版 tag 前缀：`mobile-v3.2.2` → `v3.2.2`；`v3.2.1` 原样）。比较与显示都用它
  String get version => releaseVersionOfTag(tagName);
}

/// tag → 版本号：去掉手机版前缀 `mobile-`（不区分大小写），其余原样
String releaseVersionOfTag(String tag) {
  final t = tag.trim();
  if (t.toLowerCase().startsWith(kMobileTagPrefix)) {
    return t.substring(kMobileTagPrefix.length);
  }
  return t;
}

/// 匹配到的 Android APK 资产
class MatchedApkAsset {
  const MatchedApkAsset({required this.asset, required this.matchedAbi});

  final ReleaseAsset asset;

  /// 匹配到的 ABI（通用合包兜底时为 `null`）
  final String? matchedAbi;
}

/// 解析 GitHub `/releases` 返回的 JSON 数组：跳过草稿与预发布（与旧的 `/releases/latest` 口径一致：
/// 已装正式版的用户不会被提示升级到预发布版），格式不对的单个条目跳过；整体不是数组时报错
List<ReleaseInfo> parseReleaseListJson(String jsonText) {
  final Object? decoded;
  try {
    decoded = jsonDecode(jsonText);
  } on FormatException catch (e) {
    throw FormatException('发布信息 JSON 格式无效：${e.message}');
  }
  if (decoded is! List) {
    throw const FormatException('发布信息格式无效');
  }
  final releases = <ReleaseInfo>[];
  for (final item in decoded) {
    if (item is! Map<String, dynamic>) continue;
    if (item['draft'] == true || item['prerelease'] == true) continue;
    final release = _parseRelease(item);
    if (release != null) releases.add(release);
  }
  return releases;
}

/// 在 Release 列表里挑手机版要升级到的那个：带至少一个可信 APK 资产的 Release 中版本号最大的
/// （PC 专用的 `v*` Release 没有 APK，不参与）；一个都没有时返回 `null`
ReleaseInfo? selectLatestMobileRelease(
  List<ReleaseInfo> releases, {
  bool allowInsecureLocalhost = false,
}) {
  ReleaseInfo? best;
  for (final release in releases) {
    final hasApk = release.assets.any((asset) {
      if (!isSafeApkFileName(asset.name)) return false;
      final uri = Uri.tryParse(asset.downloadUrl);
      return uri != null &&
          isTrustedGithubUri(
            uri,
            allowInsecureLocalhost: allowInsecureLocalhost,
          );
    });
    if (!hasApk) continue;
    if (best == null || compareVersions(release.version, best.version) > 0) {
      best = release;
    }
  }
  return best;
}

/// JSON 字段取字符串（类型不对按缺失处理，不抛异常：列表里一条坏数据不影响其它 Release）
String? _str(Object? value) => value is String ? value.trim() : null;

ReleaseInfo? _parseRelease(Map<String, dynamic> decoded) {
  final tagName = _str(decoded['tag_name']) ?? '';
  if (tagName.isEmpty) return null;
  final rawHtmlUrl = _str(decoded['html_url']);
  final htmlUrl = (rawHtmlUrl != null && rawHtmlUrl.isNotEmpty)
      ? rawHtmlUrl
      : kReleasesPageUrl;
  final body = _str(decoded['body']) ?? '';
  final publishedAt = _str(decoded['published_at']);
  final rawAssets = decoded['assets'];
  final assets = <ReleaseAsset>[];
  if (rawAssets is List) {
    for (final item in rawAssets) {
      if (item is! Map<String, dynamic>) continue;
      final name = _str(item['name']) ?? '';
      final url = _str(item['browser_download_url']) ?? '';
      final sizeRaw = item['size'];
      final size = sizeRaw is int ? sizeRaw : 0;
      final digest = _str(item['digest']);
      if (name.isNotEmpty && url.isNotEmpty) {
        assets.add(
          ReleaseAsset(
            name: name,
            downloadUrl: url,
            size: size,
            digest: (digest != null && digest.isNotEmpty) ? digest : null,
          ),
        );
      }
    }
  }
  return ReleaseInfo(
    tagName: tagName,
    htmlUrl: htmlUrl,
    body: body,
    assets: assets,
    publishedAt: (publishedAt != null && publishedAt.isNotEmpty)
        ? publishedAt
        : null,
  );
}

/// 按设备 `Build.SUPPORTED_ABIS`（优先级从高到低）选择最合适的 Android APK：
/// 1. 优先精确匹配发版产物 `*_android-<abi>.apk`（`mobile/scripts/build_release.py`）
/// 2. 找不到具体 ABI 时，回退到不含其它 ABI 后缀的通用 `.apk`
MatchedApkAsset? selectAndroidApk(
  List<ReleaseAsset> assets,
  List<String> supportedAbis, {
  bool allowInsecureLocalhost = false,
}) {
  final validApks = <ReleaseAsset>[];
  for (final asset in assets) {
    if (!isSafeApkFileName(asset.name)) continue;
    final uri = Uri.tryParse(asset.downloadUrl);
    if (uri == null ||
        !isTrustedGithubUri(
          uri,
          allowInsecureLocalhost: allowInsecureLocalhost,
        )) {
      continue;
    }
    validApks.add(asset);
  }
  if (validApks.isEmpty) return null;

  for (final rawAbi in supportedAbis) {
    final abi = rawAbi.trim().toLowerCase();
    if (abi.isEmpty) continue;
    final suffix = '_android-$abi.apk';
    for (final asset in validApks) {
      if (asset.name.toLowerCase().endsWith(suffix)) {
        return MatchedApkAsset(asset: asset, matchedAbi: rawAbi.trim());
      }
    }
  }

  // 兜底：若存在未分 ABI 的通用 APK（不带任何已知 `_android-<abi>.apk` 后缀）
  for (final asset in validApks) {
    final lower = asset.name.toLowerCase();
    final isAbiSpecific = kKnownAndroidAbis.any(
      (abi) => lower.endsWith('_android-$abi.apk'),
    );
    if (!isAbiSpecific) {
      return MatchedApkAsset(asset: asset, matchedAbi: null);
    }
  }
  return null;
}

/// 查找发布资产中的 `SHA256SUMS.txt`
ReleaseAsset? findChecksumsAsset(
  List<ReleaseAsset> assets, {
  bool allowInsecureLocalhost = false,
}) {
  for (final asset in assets) {
    if (asset.name.toUpperCase() != 'SHA256SUMS.TXT') continue;
    final uri = Uri.tryParse(asset.downloadUrl);
    if (uri == null ||
        !isTrustedGithubUri(
          uri,
          allowInsecureLocalhost: allowInsecureLocalhost,
        )) {
      continue;
    }
    return asset;
  }
  return null;
}

/// 解析 GitHub API 资产 `digest` 字段（如 `"sha256:<64位hex>"`）
String? parseAssetDigestSha256(String? digest) {
  if (digest == null) return null;
  final trimmed = digest.trim();
  const prefix = 'sha256:';
  if (!trimmed.toLowerCase().startsWith(prefix)) return null;
  final hex = trimmed.substring(prefix.length).trim();
  return _sha256HexRe.hasMatch(hex) ? hex.toLowerCase() : null;
}

/// 从 `SHA256SUMS.txt`（GNU `sha256sum` 格式）解析指定文件名的 SHA-256 小写十六进制摘要
String? parseSha256ForFile(String content, String fileName) {
  final target = fileName.trim();
  if (target.isEmpty) return null;
  for (final rawLine in const LineSplitter().convert(content)) {
    final line = rawLine.trim();
    if (line.isEmpty || line.startsWith('#')) continue;
    final match = RegExp(r'^([0-9a-fA-F]{64})\s+(.+)$').firstMatch(line);
    if (match == null) continue;
    final hash = match.group(1)!.toLowerCase();
    var entryName = match.group(2)!.trim();
    if (entryName.startsWith('*')) entryName = entryName.substring(1);
    if (entryName.startsWith('./')) entryName = entryName.substring(2);
    if (entryName == target) return hash;
  }
  return null;
}

/// 字节数格式化（如 `27.4 MB`、`512 KB`）
String formatByteSize(int bytes) {
  if (bytes < 0) return '0 B';
  if (bytes < 1024) return '$bytes B';
  final kb = bytes / 1024;
  if (kb < 1024) return '${kb.toStringAsFixed(kb >= 100 ? 0 : 1)} KB';
  final mb = kb / 1024;
  if (mb < 1024) return '${mb.toStringAsFixed(1)} MB';
  final gb = mb / 1024;
  return '${gb.toStringAsFixed(2)} GB';
}
