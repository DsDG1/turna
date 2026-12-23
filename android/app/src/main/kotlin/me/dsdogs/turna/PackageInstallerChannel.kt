@file:Suppress("DEPRECATION")

package me.dsdogs.turna

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.content.pm.Signature
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import androidx.core.content.FileProvider
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.io.FileInputStream
import java.io.IOException
import java.security.MessageDigest
import java.util.Locale
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * Native APK fallback installer (`turna/package_installer`).
 *
 * Every install verifies, before launching the system package installer:
 *  1. Canonical path containment under `filesDir/update_packages/`.
 *  2. Streaming SHA-256 of the APK bytes (hashed on a background thread).
 *  3. Archive package name == `expectedPackage`.
 *  4. Expected signing-certificate SHA-256 matches the APK signer/lineage AND
 *     overlaps the currently installed app's signing certificate lineage.
 *  5. `canRequestPackageInstalls()` permission (reported, never auto-granted).
 */
class PackageInstallerChannel private constructor(
    private val activity: Activity,
) {
    private val context: Context = activity.applicationContext
    private val mainHandler = Handler(Looper.getMainLooper())
    private val executor: ExecutorService = Executors.newSingleThreadExecutor()
    private var methodChannel: MethodChannel? = null

    private fun attach(flutterEngine: FlutterEngine) {
        val channel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, CHANNEL_NAME)
        channel.setMethodCallHandler { call, result -> onMethodCall(call, result) }
        methodChannel = channel
    }

    fun dispose() {
        methodChannel?.setMethodCallHandler(null)
        methodChannel = null
        mainHandler.removeCallbacksAndMessages(null)
        executor.shutdownNow()
    }

    private fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        try {
            when (call.method) {
                "getDeviceInfo" -> result.success(mapOf("sdkInt" to Build.VERSION.SDK_INT))
                "canRequestInstall" -> result.success(canRequestInstall())
                "openInstallPermissionSettings" -> openInstallPermissionSettings(result)
                "installApk" -> installApk(call, result)
                else -> result.notImplemented()
            }
        } catch (e: Exception) {
            try {
                result.error(CODE_INSTALL_FAILED, e.message ?: "Unexpected installer error", null)
            } catch (_: Exception) {
                // Never let a reply failure crash the platform thread.
            }
        }
    }

    private fun canRequestInstall(): Boolean {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            context.packageManager.canRequestPackageInstalls()
        } else {
            true
        }
    }

    private fun openInstallPermissionSettings(result: MethodChannel.Result) {
        if (canRequestInstall()) {
            result.success(true)
            return
        }
        val launched = try {
            activity.startActivity(buildInstallPermissionIntent())
            true
        } catch (_: ActivityNotFoundException) {
            launchPermissionSettingsFallback()
        } catch (_: Exception) {
            launchPermissionSettingsFallback()
        }
        result.success(launched)
    }

    private fun buildInstallPermissionIntent(): Intent {
        return Intent(
            Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
            Uri.parse("package:${context.packageName}"),
        )
    }

    private fun launchPermissionSettingsFallback(): Boolean {
        return try {
            val fallback = buildInstallPermissionIntent()
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            context.applicationContext.startActivity(fallback)
            true
        } catch (_: Exception) {
            false
        }
    }

    private fun installApk(call: MethodCall, result: MethodChannel.Result) {
        val args = readInstallArgs(call)
        if (args == null) {
            result.error(
                CODE_BAD_ARGS,
                "Non-blank string args required: path, sha256, expectedPackage, expectedCertSha256",
                null,
            )
            return
        }

        try {
            executor.execute {
                val outcome: VerificationOutcome = try {
                    VerificationOutcome.Verified(
                        verifyApk(args.path, args.sha256, args.expectedPackage, args.expectedCertSha256),
                    )
                } catch (e: InstallVerificationException) {
                    VerificationOutcome.Failed(e.code, e.message ?: "APK verification failed")
                } catch (e: Exception) {
                    VerificationOutcome.Failed(CODE_INVALID_APK, e.message ?: "APK verification failed")
                }

                try {
                    mainHandler.post {
                        try {
                            when (outcome) {
                                is VerificationOutcome.Failed -> {
                                    result.error(outcome.code, outcome.message, null)
                                }
                                is VerificationOutcome.Verified -> {
                                    if (!canRequestInstall()) {
                                        result.error(
                                            CODE_PERMISSION_REQUIRED,
                                            "Permission to install unknown apps is not granted",
                                            null,
                                        )
                                    } else {
                                        launchVerifiedApk(outcome.file, result)
                                    }
                                }
                            }
                        } catch (_: Exception) {
                            // MethodChannel replies are one-shot; never rethrow here.
                        }
                    }
                } catch (_: Exception) {
                    // Main looper no longer accepts callbacks (activity teardown).
                }
            }
        } catch (e: Exception) {
            result.error(CODE_INSTALL_FAILED, "Installer executor unavailable: ${e.message}", null)
        }
    }

    private fun readInstallArgs(call: MethodCall): InstallArgs? {
        val path = runCatching { call.argument<String>("path") }.getOrNull()
        val sha256 = runCatching { call.argument<String>("sha256") }.getOrNull()
        val expectedPackage = runCatching { call.argument<String>("expectedPackage") }.getOrNull()
        val expectedCertSha256 = runCatching { call.argument<String>("expectedCertSha256") }.getOrNull()
        if (
            path.isNullOrBlank() ||
            sha256.isNullOrBlank() ||
            expectedPackage.isNullOrBlank() ||
            expectedCertSha256.isNullOrBlank()
        ) {
            return null
        }
        return InstallArgs(path, sha256, expectedPackage, expectedCertSha256)
    }

    private fun verifyApk(
        path: String,
        sha256: String,
        expectedPackage: String,
        expectedCertSha256: String,
    ): File {
        val apkFile = File(path)
        val allowedDir = try {
            File(context.filesDir, UPDATE_PACKAGES_DIR_NAME).canonicalFile
        } catch (e: IOException) {
            throw InstallVerificationException(CODE_INVALID_PATH, "Cannot resolve update_packages dir: ${e.message}")
        }
        val canonicalApk = try {
            apkFile.canonicalFile
        } catch (e: IOException) {
            throw InstallVerificationException(CODE_INVALID_PATH, "Cannot resolve APK path: ${e.message}")
        }
        if (!canonicalApk.path.startsWith(allowedDir.path + File.separator)) {
            throw InstallVerificationException(
                CODE_INVALID_PATH,
                "APK path must be inside ${allowedDir.absolutePath}",
            )
        }
        if (!canonicalApk.exists() || !canonicalApk.isFile || !canonicalApk.canRead()) {
            throw InstallVerificationException(
                CODE_INVALID_PATH,
                "APK file does not exist or is not readable: $path",
            )
        }

        val actualSha256 = try {
            sha256OfFile(canonicalApk)
        } catch (e: Exception) {
            throw InstallVerificationException(CODE_SHA256_MISMATCH, "Failed to hash APK: ${e.message}")
        }
        if (!actualSha256.equals(normalizeHex(sha256), ignoreCase = true)) {
            throw InstallVerificationException(
                CODE_SHA256_MISMATCH,
                "APK SHA-256 mismatch (actual=$actualSha256)",
            )
        }

        val archiveInfo: PackageInfo = try {
            context.packageManager.getPackageArchiveInfo(canonicalApk.absolutePath, signingFlags())
                ?: throw InstallVerificationException(CODE_INVALID_APK, "File is not a valid APK archive")
        } catch (e: InstallVerificationException) {
            throw e
        } catch (e: Exception) {
            throw InstallVerificationException(CODE_INVALID_APK, "Cannot parse APK metadata: ${e.message}")
        }
        if (archiveInfo.packageName != expectedPackage) {
            throw InstallVerificationException(
                CODE_PACKAGE_MISMATCH,
                "APK package '${archiveInfo.packageName}' does not match '$expectedPackage'",
            )
        }

        val apkCerts = extractSignerCertificates(archiveInfo)
        val apkLineage = apkCerts.current + apkCerts.history
        if (apkLineage.isEmpty()) {
            throw InstallVerificationException(CODE_CERT_MISMATCH, "APK has no signing certificates")
        }
        val normalizedExpectedCert = normalizeHex(expectedCertSha256)
        if (normalizedExpectedCert !in apkCerts.current && normalizedExpectedCert !in apkCerts.history) {
            throw InstallVerificationException(
                CODE_CERT_MISMATCH,
                "Expected certificate SHA-256 is not among APK signers",
            )
        }

        val installedInfo: PackageInfo = try {
            context.packageManager.getPackageInfo(context.packageName, signingFlags())
        } catch (e: Exception) {
            throw InstallVerificationException(
                CODE_CERT_MISMATCH,
                "Cannot read installed app certificates: ${e.message}",
            )
        }
        val installedCerts = extractSignerCertificates(installedInfo)
        val lineageMatchesInstalled = apkLineage.intersect(installedCerts.current).isNotEmpty() ||
            (
                normalizedExpectedCert in installedCerts.current &&
                    normalizedExpectedCert in apkLineage
                )
        if (!lineageMatchesInstalled) {
            throw InstallVerificationException(
                CODE_CERT_MISMATCH,
                "APK signing certificate does not match the installed app signing certificate",
            )
        }

        return canonicalApk
    }

    private fun signingFlags(): Int {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            PackageManager.GET_SIGNING_CERTIFICATES
        } else {
            PackageManager.GET_SIGNATURES
        }
    }

    private fun extractSignerCertificates(packageInfo: PackageInfo): SignerCertificates {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            val signingInfo = packageInfo.signingInfo
                ?: return SignerCertificates(emptySet(), emptySet())
            val current = signingInfo.apkContentsSigners.orEmpty()
                .mapNotNull { signatureSha256(it) }
                .toSet()
            val history = signingInfo.signingCertificateHistory.orEmpty()
                .mapNotNull { signatureSha256(it) }
                .toSet()
            return SignerCertificates(current, history)
        }
        val legacy = packageInfo.signatures.orEmpty()
            .mapNotNull { signatureSha256(it) }
            .toSet()
        return SignerCertificates(legacy, emptySet())
    }

    private fun signatureSha256(signature: Signature): String? {
        return try {
            toLowerHex(sha256Digest(signature.toByteArray()))
        } catch (_: Exception) {
            null
        }
    }

    private fun sha256OfFile(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        FileInputStream(file).use { input ->
            val buffer = ByteArray(HASH_BUFFER_BYTES)
            while (true) {
                val read = input.read(buffer)
                if (read == -1) break
                if (read > 0) digest.update(buffer, 0, read)
            }
        }
        return toLowerHex(digest.digest())
    }

    private fun sha256Digest(bytes: ByteArray): ByteArray {
        return MessageDigest.getInstance("SHA-256").digest(bytes)
    }

    private fun toLowerHex(bytes: ByteArray): String {
        val alphabet = "0123456789abcdef"
        val chars = CharArray(bytes.size * 2)
        for (i in bytes.indices) {
            val value = bytes[i].toInt() and 0xFF
            chars[i * 2] = alphabet[value ushr 4]
            chars[i * 2 + 1] = alphabet[value and 0x0F]
        }
        return String(chars)
    }

    private fun normalizeHex(value: String): String {
        return value.filterNot { it == ':' || it.isWhitespace() }.lowercase(Locale.US)
    }

    private fun launchVerifiedApk(file: File, result: MethodChannel.Result) {
        val authority = context.packageName + FILE_PROVIDER_AUTHORITY_SUFFIX
        val uri: Uri = try {
            FileProvider.getUriForFile(context, authority, file)
        } catch (e: Exception) {
            result.error(CODE_INSTALL_FAILED, "Cannot create FileProvider Uri ($authority): ${e.message}", null)
            return
        }

        val viewLaunchError: Exception? = try {
            val viewIntent = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uri, APK_MIME_TYPE)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            activity.startActivity(viewIntent)
            null
        } catch (e: Exception) {
            e
        }
        if (viewLaunchError == null) {
            result.success(true)
            return
        }

        val installLaunchError: Exception? = try {
            val installIntent = Intent(Intent.ACTION_INSTALL_PACKAGE, uri).apply {
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            activity.startActivity(installIntent)
            null
        } catch (e: Exception) {
            e
        }
        if (installLaunchError == null) {
            result.success(true)
        } else {
            result.error(
                CODE_INSTALL_FAILED,
                "Unable to launch package installer: ${installLaunchError.message ?: viewLaunchError.message}",
                null,
            )
        }
    }

    private data class InstallArgs(
        val path: String,
        val sha256: String,
        val expectedPackage: String,
        val expectedCertSha256: String,
    )

    private data class SignerCertificates(
        val current: Set<String>,
        val history: Set<String>,
    )

    private sealed class VerificationOutcome {
        data class Verified(val file: File) : VerificationOutcome()
        data class Failed(val code: String, val message: String) : VerificationOutcome()
    }

    private class InstallVerificationException(
        val code: String,
        message: String,
    ) : Exception(message)

    companion object {
        const val CHANNEL_NAME = "turna/package_installer"
        const val FILE_PROVIDER_AUTHORITY_SUFFIX = ".fileprovider"
        private const val UPDATE_PACKAGES_DIR_NAME = "update_packages"
        private const val APK_MIME_TYPE = "application/vnd.android.package-archive"
        private const val HASH_BUFFER_BYTES = 1024 * 1024

        private const val CODE_BAD_ARGS = "BAD_ARGS"
        private const val CODE_INVALID_PATH = "INVALID_PATH"
        private const val CODE_SHA256_MISMATCH = "SHA256_MISMATCH"
        private const val CODE_INVALID_APK = "INVALID_APK"
        private const val CODE_PACKAGE_MISMATCH = "PACKAGE_MISMATCH"
        private const val CODE_CERT_MISMATCH = "CERT_MISMATCH"
        private const val CODE_PERMISSION_REQUIRED = "PERMISSION_REQUIRED"
        private const val CODE_INSTALL_FAILED = "INSTALL_FAILED"

        fun register(activity: Activity, flutterEngine: FlutterEngine): PackageInstallerChannel {
            return PackageInstallerChannel(activity).also { it.attach(flutterEngine) }
        }
    }
}
