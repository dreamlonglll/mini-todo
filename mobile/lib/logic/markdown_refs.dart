// Markdown 里的图片引用、图片尺寸后缀与链接白名单。
//
// - 图片：规范形式 `minitodo-image://<文件名>`（跨端契约 K5），渲染时映射到本机 `imagesDir()/<文件名>`；兼容旧数据里的
//   `http(s)://asset.localhost/<…>/images/<文件名>`、`asset://localhost/<…>`（按文件名映射，保存时换回规范形式）。
//   规则移植自 PC `util/image_ref.rs`（原 `utils/imageRef.ts` 的正则，Dart 的 RegExp 与 JS 同样支持回溯与零宽断言）。
// - 尺寸：alt 的后缀（Obsidian 写法）`![a|300](…)` 宽 300、`![a|300x200](…)` 宽高都指定（PC `ui/markdown/image.rs`）。
// - 链接：只放行 http / https / mailto（PC `util/file_link.rs`；手机上没有"在资源管理器中定位"，`file:///` 一律拦截）。

/// 规范引用前缀
const String kImageRefScheme = 'minitodo-image://';

/// 允许上传的图片扩展名（小写）
const List<String> kImageExtensions = [
  'png',
  'jpg',
  'jpeg',
  'webp',
  'gif',
  'bmp',
];

/// 单张图片上限 20MB（Rust 同样校验）
const int kMaxImageBytes = 20 * 1024 * 1024;

/// 新插入图片的默认显示宽度：原图更宽时插入 `|240`
const int kImageInsertWidth = 240;

const String _safeName = r'[A-Za-z0-9][A-Za-z0-9._-]{0,127}';
const String _nameEnd = r'(?![A-Za-z0-9._%-])';
const String _sep = r'(?:%5[Cc]|%2[Ff]|/)';
const String _pathChar = r"(?:[A-Za-z0-9\-_.!~*'()/]|\\[()]|%[0-9A-Fa-f]{2})";

final RegExp _imageRefPattern = RegExp(
  'minitodo-image://($_safeName)$_nameEnd'
  '|(?:https?://asset\\.localhost|asset://localhost)/$_pathChar*?${_sep}images$_sep($_safeName)$_nameEnd',
);

/// 是否为安全的图片文件名：`^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$` 且不含 `..`
bool isSafeImageName(String name) =>
    RegExp('^$_safeName\$').hasMatch(name) && !name.contains('..');

/// 规范引用 `minitodo-image://<name>`
String toImageRef(String name) => '$kImageRefScheme$name';

/// 旧数据 → 存储形式：父目录为 images 的旧 asset URL 换回规范引用（幂等；不安全的文件名原样保留）
String toStorageMarkdown(String markdown) {
  if (markdown.isEmpty) return markdown;
  return markdown.replaceAllMapped(_imageRefPattern, (m) {
    final name = m.group(1) ?? m.group(2)!;
    return isSafeImageName(name) ? toImageRef(name) : m.group(0)!;
  });
}

/// 一个完整的图片地址指向的本机图片文件名（规范引用或旧 asset URL，且文件名安全）；其它 `null`
String? imageNameOfUrl(String url) {
  final m = _imageRefPattern.matchAsPrefix(url);
  if (m == null || m.end != url.length) return null;
  final name = m.group(1) ?? m.group(2)!;
  return isSafeImageName(name) ? name : null;
}

/// 图片显示尺寸
class ImageSize {
  const ImageSize(this.width, [this.height]);

  final int width;
  final int? height;

  @override
  bool operator ==(Object other) =>
      other is ImageSize && other.width == width && other.height == height;

  @override
  int get hashCode => Object.hash(width, height);

  @override
  String toString() => height == null ? '$width' : '${width}x$height';
}

/// 拆出 alt 末尾的尺寸后缀：`截图|300` → (`截图`, 300)，`截图|300x200` → (`截图`, 300×200)；
/// 不是合法后缀（非数字、0、超过 5 位）时原样返回、没有尺寸
(String, ImageSize?) splitSizeSuffix(String alt) {
  int? number(String text) {
    final t = text.trim();
    if (t.isEmpty || t.length > 5 || !RegExp(r'^[0-9]+$').hasMatch(t)) {
      return null;
    }
    final v = int.parse(t);
    return v > 0 ? v : null;
  }

  final bar = alt.lastIndexOf('|');
  if (bar < 0) return (alt, null);
  final name = alt.substring(0, bar);
  final suffix = alt.substring(bar + 1);
  final cross = suffix.indexOf(RegExp('[xX×]'));
  final widthText = cross < 0 ? suffix : suffix.substring(0, cross);
  final width = number(widthText);
  if (width == null) return (alt, null);
  int? height;
  if (cross >= 0) {
    height = number(suffix.substring(cross + 1));
    if (height == null) return (alt, null);
  }
  return (name.trimRight(), ImageSize(width, height));
}

/// `![alt](minitodo-image://name)`；`width` 有值时 alt 带尺寸后缀 `|宽`（alt 里的方括号与反斜杠转义）
String imageMarkdown(String alt, String fileName, {int? width}) {
  final escaped = alt.replaceAllMapped(RegExp(r'[\[\]\\]'), (m) => '\\${m[0]}');
  final suffix = width == null ? '' : '|$width';
  return '![$escaped$suffix](${toImageRef(fileName)})';
}

/// 新插入图片的默认显示宽度：原图宽于 [kImageInsertWidth] 时缩到它，否则 `null`（按原始尺寸，小图不放大）
int? insertWidthFor(int? naturalWidth, int? naturalHeight) {
  if (naturalWidth == null || naturalHeight == null) return null;
  return naturalWidth > kImageInsertWidth && naturalHeight > 0
      ? kImageInsertWidth
      : null;
}

/// 推断上传图片的扩展名（小写）：优先 MIME，其次文件名；不在白名单内返回 `null`
String? resolveImageExtension(String name, String? mime) {
  final fromMime = switch ((mime ?? '').toLowerCase()) {
    'image/png' => 'png',
    'image/jpeg' || 'image/jpg' || 'image/pjpeg' => 'jpg',
    'image/webp' => 'webp',
    'image/gif' => 'gif',
    'image/bmp' || 'image/x-ms-bmp' => 'bmp',
    _ => null,
  };
  if (fromMime != null) return fromMime;
  final dot = name.lastIndexOf('.');
  if (dot < 0) return null;
  final ext = name.substring(dot + 1).toLowerCase();
  return kImageExtensions.contains(ext) ? ext : null;
}

/// 链接的去向
sealed class LinkTarget {
  const LinkTarget();
}

/// http / https / mailto：交给系统默认程序（地址已规范化）
class ExternalLink extends LinkTarget {
  const ExternalLink(this.uri);
  final Uri uri;
}

/// 白名单外：什么都不做
class BlockedLink extends LinkTarget {
  const BlockedLink();
}

/// 按协议白名单解析链接。浏览器（WHATWG）会去掉地址里的制表符 / 换行再解析，这里同样去掉，
/// `JaVa\tScript:` 之类的写法绕不过去；相对地址没有协议，直接拦截
LinkTarget resolveLinkTarget(String href) {
  final raw = href.trim().replaceAll(RegExp('[\t\n\r]'), '');
  if (raw.isEmpty) return const BlockedLink();
  final Uri uri;
  try {
    uri = Uri.parse(raw);
  } on FormatException {
    return const BlockedLink();
  }
  switch (uri.scheme.toLowerCase()) {
    case 'http' || 'https':
      return uri.host.isEmpty ? const BlockedLink() : ExternalLink(uri);
    case 'mailto':
      return ExternalLink(uri);
    default:
      return const BlockedLink();
  }
}
