/// Delivery channel a signed release belongs to.
///
/// The channel id is both the manifest field and the path segment in the
/// release endpoint (`<base>/<channel>/release.json`).
enum ReleaseChannel {
  dev('dev'),
  staging('staging'),
  prod('prod');

  const ReleaseChannel(this.id);

  final String id;

  static ReleaseChannel? tryParse(String value) {
    for (final channel in values) {
      if (channel.id == value) return channel;
    }
    return null;
  }
}
