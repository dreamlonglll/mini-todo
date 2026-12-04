import Flutter
import UIKit
import UserNotifications
import workmanager_apple

/// 后台周期同步的任务标识：与 Info.plist 的 BGTaskSchedulerPermittedIdentifiers、
/// Dart 侧 `kSyncTaskUniqueName`（lib/services/background_sync.dart）一致
private let syncTaskIdentifier = "mini_todo.sync"

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate {
  override func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    // flutter_local_notifications：App 在前台时也显示提醒、点通知回调到 Dart
    UNUserNotificationCenter.current().delegate = self as? UNUserNotificationCenterDelegate

    // workmanager：后台任务另起的 FlutterEngine 也要注册插件（path_provider、通知等）；
    // BGTaskScheduler 的启动处理器必须在启动完成之前登记。真正提交任务由 Dart 侧 registerPeriodicTask 做，
    // 每次执行完插件按这里的间隔再提交下一次（何时执行由 iOS 决定，可能很久才一次，甚至不执行）
    WorkmanagerPlugin.setPluginRegistrantCallback { registry in
      GeneratedPluginRegistrant.register(with: registry)
    }
    WorkmanagerPlugin.registerPeriodicTask(
      withIdentifier: syncTaskIdentifier,
      earliestBeginInSeconds: NSNumber(value: 15 * 60)
    )

    return super.application(application, didFinishLaunchingWithOptions: launchOptions)
  }

  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)
  }
}
