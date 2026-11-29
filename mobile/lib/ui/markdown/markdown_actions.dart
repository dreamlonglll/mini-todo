// Markdown 里的点击：链接按白名单交给系统程序；图片打开全屏预览。

import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../logic/markdown_refs.dart';
import '../../services/platform_services.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import 'markdown_view.dart';

/// 链接点击（只放行 http / https / mailto）
Future<void> openMarkdownLink(BuildContext context, String href) async {
  switch (resolveLinkTarget(href)) {
    case ExternalLink(:final uri):
      final services = context.read<PlatformServices>();
      final ok = await services.openExternal(uri);
      if (!ok && context.mounted) {
        showMessage(context, '无法打开链接：$uri', kind: MessageKind.warning);
      }
    case BlockedLink():
      showMessage(context, '已拦截不支持的链接', kind: MessageKind.warning);
  }
}

/// 图片全屏预览（双指缩放）
void openImagePreview(BuildContext context, MarkdownImage image) {
  Navigator.of(context).push(
    MaterialPageRoute<void>(
      fullscreenDialog: true,
      builder: (_) => ImagePreviewPage(image: image),
    ),
  );
}

class ImagePreviewPage extends StatelessWidget {
  const ImagePreviewPage({super.key, required this.image});

  final MarkdownImage image;

  @override
  Widget build(BuildContext context) {
    final file = image.file;
    final url = image.url;
    Widget broken(BuildContext context, Object _, StackTrace? _) => Text(
      image.alt.isEmpty ? '图片无法显示' : image.alt,
      style: const TextStyle(color: Colors.white70),
    );
    final Widget picture = file != null
        ? Image.file(file, errorBuilder: broken)
        : Image.network(url ?? '', errorBuilder: broken);
    return Scaffold(
      backgroundColor: Colors.black,
      appBar: AppBar(
        backgroundColor: Colors.black,
        foregroundColor: Colors.white,
        iconTheme: const IconThemeData(color: Colors.white),
        leading: IconButton(
          tooltip: '关闭',
          icon: const EpIcon(Ep.close, color: Colors.white),
          onPressed: () => Navigator.of(context).pop(),
        ),
        title: Text(
          image.alt,
          style: const TextStyle(color: Colors.white, fontSize: 15),
          overflow: TextOverflow.ellipsis,
        ),
      ),
      body: InteractiveViewer(maxScale: 6, child: Center(child: picture)),
    );
  }
}
