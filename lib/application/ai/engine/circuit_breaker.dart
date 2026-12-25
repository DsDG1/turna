/// Three-state circuit breaker for external AI endpoints.
///
/// Mirrors the Python/Rust circuit breakers: after [failureThreshold]
/// consecutive transport/5xx failures the breaker opens for [cooldown], then
/// allows one half-open probe. A successful probe closes the circuit; another
/// failure restarts the cooldown.
class CircuitBreakerOpenException implements Exception {
  const CircuitBreakerOpenException({required this.retryAfter});

  /// Remaining cooldown before another probe is allowed (zero when a
  /// half-open probe is already in flight).
  final Duration retryAfter;

  @override
  String toString() =>
      'AI endpoint circuit is open; retry after ${retryAfter.inSeconds}s';
}

enum CircuitState { closed, open, halfOpen }

class CircuitBreaker {
  CircuitBreaker({
    this.failureThreshold = 5,
    this.cooldown = const Duration(seconds: 30),
    DateTime Function()? now,
  }) : _now = now ?? DateTime.now;

  final int failureThreshold;
  final Duration cooldown;
  final DateTime Function() _now;

  int _consecutiveFailures = 0;
  DateTime? _openedAt;
  bool _probeInFlight = false;

  CircuitState get state {
    final openedAt = _openedAt;
    if (openedAt == null) return CircuitState.closed;
    if (_probeInFlight) return CircuitState.halfOpen;
    return _now().difference(openedAt) >= cooldown
        ? CircuitState.halfOpen
        : CircuitState.open;
  }

  int get consecutiveFailures => _consecutiveFailures;

  /// Reserve permission to make one external call.
  ///
  /// Throws [CircuitBreakerOpenException] while the circuit is open. The
  /// half-open state allows exactly one probe at a time.
  void beforeRequest() {
    final openedAt = _openedAt;
    if (openedAt == null) return;
    final elapsed = _now().difference(openedAt);
    if (elapsed < cooldown) {
      throw CircuitBreakerOpenException(retryAfter: cooldown - elapsed);
    }
    if (_probeInFlight) {
      throw const CircuitBreakerOpenException(retryAfter: Duration.zero);
    }
    _probeInFlight = true;
  }

  void recordSuccess() {
    _consecutiveFailures = 0;
    _openedAt = null;
    _probeInFlight = false;
  }

  void recordFailure() {
    _probeInFlight = false;
    if (_openedAt != null) {
      // A failed half-open probe restarts the cooldown from now.
      _openedAt = _now();
      return;
    }
    _consecutiveFailures++;
    if (_consecutiveFailures >= failureThreshold) {
      _openedAt = _now();
    }
  }

  /// Release a reserved probe without counting a failure (e.g. cancellation).
  void cancelRequest() {
    _probeInFlight = false;
  }
}
