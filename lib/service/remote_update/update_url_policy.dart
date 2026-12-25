import 'dart:io';

class UpdateUrlException implements Exception {
  const UpdateUrlException(this.message, {this.cause});

  final String message;
  final Object? cause;

  @override
  String toString() => cause == null
      ? 'UpdateUrlException: $message'
      : 'UpdateUrlException: $message ($cause)';
}

/// URL policy shared by manual course OTA and signed release downloads.
///
/// HTTPS is required unless [allowInsecureHttp] is explicitly enabled, and
/// even then cleartext HTTP is limited to loopback / private-LAN hosts.
/// Credentials, query strings and fragments are rejected because artifact
/// URLs must be cacheable, auditable and free of secrets.
class UpdateUrlPolicy {
  const UpdateUrlPolicy({this.allowInsecureHttp = false});

  final bool allowInsecureHttp;

  Uri resolve(String raw, {Uri? base}) {
    if (raw.isEmpty ||
        raw.contains('\\') ||
        raw.codeUnits.any((unit) => unit <= 32 || unit == 127)) {
      throw const UpdateUrlException('下载地址无效');
    }
    final Uri parsed;
    final Uri uri;
    try {
      parsed = Uri.parse(raw);
      uri = base == null ? parsed : base.resolveUri(parsed);
      // Accessing port also validates malformed/overflowing port values.
      final _ = uri.port;
    } on FormatException catch (error) {
      throw UpdateUrlException('下载地址无效', cause: error);
    } on UnsupportedError catch (error) {
      throw UpdateUrlException('下载地址无效', cause: error);
    }
    if ((uri.scheme != 'https' && uri.scheme != 'http') ||
        uri.host.isEmpty ||
        uri.userInfo.isNotEmpty ||
        uri.hasQuery ||
        uri.hasFragment) {
      throw const UpdateUrlException('下载地址必须为无凭据、无查询参数的 HTTPS URL');
    }
    if (uri.scheme == 'http' &&
        (!allowInsecureHttp || !isLoopbackOrPrivateHost(uri.host))) {
      throw const UpdateUrlException('HTTP 仅允许显式启用并用于回环或局域网地址');
    }
    return uri;
  }

  static bool isRedirect(int statusCode) =>
      statusCode == 301 ||
      statusCode == 302 ||
      statusCode == 303 ||
      statusCode == 307 ||
      statusCode == 308;

  static bool isLoopbackOrPrivateHost(String host) {
    final normalized =
        host.toLowerCase().replaceAll('[', '').replaceAll(']', '');
    if (normalized == 'localhost' || normalized.endsWith('.local')) {
      return true;
    }
    final address = InternetAddress.tryParse(normalized);
    if (address == null || address.isLoopback || address.isLinkLocal) {
      return address != null;
    }
    if (address.type == InternetAddressType.IPv4) {
      final parts = normalized.split('.').map(int.parse).toList();
      return parts[0] == 10 ||
          (parts[0] == 172 && parts[1] >= 16 && parts[1] <= 31) ||
          (parts[0] == 192 && parts[1] == 168);
    }
    final firstByte = int.tryParse(normalized.split(':').first, radix: 16);
    return firstByte != null && firstByte & 0xfe00 == 0xfc00;
  }
}
