package com.minitodo.mini_todo

import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.File

class MainActivity : FlutterActivity() {
    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, UPDATER_CHANNEL)
            .setMethodCallHandler(::handleUpdaterCall)
    }

    private fun handleUpdaterCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "supportedAbis" -> result.success(Build.SUPPORTED_ABIS.toList())
            "canInstallPackages" -> result.success(canInstallPackages())
            "openInstallPermissionSettings" -> result.success(openInstallPermissionSettings())
            "installApk" -> {
                val path = call.argument<String>("path")
                if (path.isNullOrBlank()) {
                    result.error("INVALID_ARGS", "缺少安装包路径", null)
                    return
                }
                installApk(path, result)
            }
            else -> result.notImplemented()
        }
    }

    private fun canInstallPackages(): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.O || packageManager.canRequestPackageInstalls()

    private fun openInstallPermissionSettings(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return true
        val packageUri = Uri.parse("package:$packageName")
        val candidates = listOf(
            Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, packageUri),
            Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, packageUri),
        )
        for (intent in candidates) {
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            try {
                startActivity(intent)
                return true
            } catch (_: ActivityNotFoundException) {
                // 少数定制 ROM 缺少未知来源页，退回应用详情页
            }
        }
        return false
    }

    private fun installApk(path: String, result: MethodChannel.Result) {
        if (!canInstallPackages()) {
            result.success("permission_required")
            return
        }
        try {
            val updatesDir = File(cacheDir, "updates").canonicalFile
            val apkFile = File(path).canonicalFile
            val prefix = updatesDir.path + File.separator
            if (!apkFile.path.startsWith(prefix) ||
                !apkFile.isFile ||
                !apkFile.name.endsWith(".apk", ignoreCase = true)
            ) {
                result.error("INVALID_APK", "安装包文件无效或不在允许的缓存目录内", null)
                return
            }
            val uri = FileProvider.getUriForFile(
                this,
                "$packageName.update_fileprovider",
                apkFile,
            )
            val intent = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uri, "application/vnd.android.package-archive")
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            startActivity(intent)
            result.success("started")
        } catch (e: ActivityNotFoundException) {
            result.error("NO_INSTALLER", "未找到系统应用安装器", e.message)
        } catch (e: SecurityException) {
            result.error("SECURITY_ERROR", "缺少安装权限：${e.message}", null)
        } catch (e: Exception) {
            result.error("INSTALL_ERROR", e.message ?: "无法调起系统安装器", null)
        }
    }

    companion object {
        private const val UPDATER_CHANNEL = "com.minitodo.mini_todo/updater"
    }
}
