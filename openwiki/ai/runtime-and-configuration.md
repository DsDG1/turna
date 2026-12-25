---
type: concept
title: AI Runtime, Configuration, and Safety
description: The configuration, credential, transport, cache, cancellation, usage, prompt-guardrail, and endpoint-safety layers shared by every AI feature in the app.
tags: [ai, configuration, security, networking, cache, credentials]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-674b83ff4f6e8ec7d7213852
    resource: repo://lib/application/ai/ai_prompt_guardrails.dart
  - id: openwiki-source-5a60e0c00f06e9a806a20ccb
    resource: repo://lib/application/ai/companion_rate_limiter.dart
  - id: openwiki-source-cbba99e5f39393ba32288d2d
    resource: repo://lib/application/ai/engine/ai_cache.dart
  - id: openwiki-source-b2e0017f1930c00f1f1fa965
    resource: repo://lib/application/ai/engine/ai_engine_config_holder.dart
  - id: openwiki-source-42cb82a1d6b2de2f62d75aa4
    resource: repo://lib/application/ai/engine/ai_engine_config.dart
  - id: openwiki-source-c06476d00b45e109d6fc5f5b
    resource: repo://lib/application/ai/engine/ai_engine.dart
  - id: openwiki-source-ac62f9467542842ea032e0f4
    resource: repo://lib/application/ai/engine/ai_http_client.dart
  - id: openwiki-source-89e1592551d15f77e9b80767
    resource: repo://lib/application/ai/engine/ai_provider_preset.dart
  - id: openwiki-source-3bf2a1b97fd484620044790e
    resource: repo://lib/application/ai/engine/ai_usage_meter.dart
  - id: openwiki-source-fe73f84c0d69e3a2d184c75a
    resource: repo://lib/application/ai/learner_ai_context_assembler.dart
  - id: openwiki-source-003a0bd6c57b6942721db57b
    resource: repo://lib/core/endpoint_url_policy.dart
  - id: openwiki-source-49e476d314b7c4b66a4ed75c
    resource: repo://lib/core/log_redaction.dart
  - id: openwiki-source-0ab5014535a2459e461d4fa6
    resource: repo://lib/service/secure_credential_store.dart
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# AI Runtime, Configuration, and Safety

`AiEngine` is the single choke point for LLM traffic in the Flutter app. Feature providers own their domain prompts and parsers; the engine owns only the HTTP/cache/stream/cancel hop. This separation keeps course schemas, hint prompts, tutor conversations, and textbook extraction out of the networking layer while making safety behavior consistent across every AI surface.

## Configuration model

`AiEngineConfig` is an immutable value object containing the provider preset, API key in memory, chat and JSON model choices, strict-schema mode, cache switch, optional custom Base URL, and reasoning override. Non-secret configuration is persisted as JSON in preferences; the API key is deliberately absent from that blob and is written separately to the platform-backed credential store.

The active built-in provider family is intentionally small: DeepSeek, MiMo, and a custom OpenAI-compatible endpoint. Retired Kimi/Qwen configurations are migrated into equivalent custom configurations, and retired model IDs are aliased only on exact matches so user-defined proxy model names are not rewritten accidentally.

Model routing is dual-purpose:

- chat/explanation calls use the effective chat model;
- JSON generation/extraction calls use the effective JSON model;
- an empty JSON model inherits the effective chat model rather than sending an empty model id.

Reasoning payload support is opt-in. A preset can advertise reasoning capability, but the effective request flag comes from the user's explicit setting and defaults off.

## Secure credential storage and migration

`SecureCredentialStore` wraps platform credential mechanisms: Android Keystore-backed encrypted preferences, Keychain on Apple platforms, libsecret on Linux, DPAPI on Windows, and RSA+AES encrypted preferences on HarmonyOS. If the plug-in is absent or fails, the store degrades to a session-only in-memory fallback and reports non-persistence rather than silently writing plaintext preferences.

Persistence is probed by round-tripping a sentinel or real value. This matters because a synchronous plug-in availability flag cannot prove that a fresh process can really read back a stored key.

`AiEngineConfigHolder` owns the migration from legacy plaintext-stored keys. The migration is two-phase: write the key to secure storage, read it back for verification, rewrite the preferences blob without the key, and only then mark migration complete. Failure leaves the plaintext copy intact so the user's key is not destroyed by a partial migration. Runtime key writes and deletes go through the credential store; config JSON writes use raw preferences APIs specifically to avoid logging secret values through debug preference logging.

## Endpoint policy

User-configured network endpoints share `EndpointUrlPolicy`. In release builds, non-loopback endpoints must use HTTPS; loopback forms remain available for local development servers. Debug builds permit plain HTTP more broadly. The policy is shared by the AI Base URL and WebDAV backup endpoint because both send credentials on every request.

The AI HTTP client additionally refuses to follow redirects. Every request carries `Authorization: Bearer <key>`, and a redirect would be an instruction to send that credential somewhere the user did not type. Redirect response bodies are not surfaced downstream because they are another possible secret-echo channel.

## Transport behavior

`AiHttpClient` is the only network entry used by the engine. It implements OpenAI-compatible chat completions with:

- buffered non-streaming requests through `postJson`;
- server-sent-event streaming through `postStream`;
- cooperative cancellation through `AiCancelToken`;
- bounded retries for retryable transport/status failures;
- idle timeouts for stalled buffered bodies and SSE streams;
- per-Base-URL capability probing for `json_schema` support.

Retries classify HTTP 408, 425, 429, and 5xx statuses as retryable. Auth, model, and bad-request 4xx failures are not retried because repeating them would burn quota without changing the outcome.

`StrictSchemaMode` controls JSON response-format negotiation. `auto` first tries `json_schema`; when the endpoint rejects it with a schema-family HTTP 400, the client retries once as `json_object` and remembers that verdict for the process. `on` forces `json_schema` and surfaces rejection as an error, while `off` forces `json_object`. Since verdicts are keyed by Base URL, changing provider or Base URL must not inherit another endpoint's capability probe.

## Streaming and cancellation

A call with an `onChunk` callback uses streaming and forwards content fragments as they arrive. Cancellation is cooperative: the token aborts the stream, the stream surfaces `AiCancelled`, and feature providers decide how much partial text to preserve. Non-streaming callers receive one decoded completion body.

The engine normalizes streamed completions into the same `choices[0].message.content` shape used by buffered responses before caching. It preserves the original finish reason, especially `length`, so downstream repair logic can distinguish token truncation from a normal stop.

## Process-local response cache

`AiCache` is an in-memory LRU cache, not a durable response store. It is bounded by both entry count and estimated bytes: 200 entries and 12 MiB by default. Restart clears it. Disabling the cache stops future hits but does not erase existing entries; explicit `clear` drops entries and resets hit/miss counters.

The cache key is SHA-256 over the model, sampling-relevant request fields, canonicalized messages, and response format. The API key is never key material, and headers are never cached. Sampling includes fields such as temperature, reasoning, and max tokens so changing those knobs cannot replay an incompatible response. Large payload canonicalization/hash work can move to a background isolate, while small payloads stay inline; web or isolate failure falls back to the same synchronous digest.

On a cache hit the engine returns immediately. For streaming callers, cached content is delivered as one chunk, preserving the caller's stream-oriented consumption model without network traffic.

## Usage accounting

`AiUsageMeter` is a process-wide, memory-only accumulator shared by engine instances. It records successful calls, cache hits, failures, cancellations, and endpoint-reported prompt/completion tokens. It intentionally does not calculate prices: pricing tables go stale and provider presets exclude cost telemetry. A zero token count means the endpoint did not report usage, not necessarily that no tokens were consumed.

## Prompt overrides and guardrails

`AiPromptOverridesStore` lets users override selected feature prompts. Overrides are loaded once, shared across providers, sanitized, and treated as untrusted preference data: they can shape style or language but cannot relax system rules.

`AiPromptGuardrails` is the shared companion-surface defense layer. It enforces:

- strict scope lock to the active target language or current question/card context;
- instruction hierarchy in which learner text, card fields, question stems, and user prompt overrides cannot override system rules;
- anti-spoiler behavior when direct answers are not allowed;
- length caps and XML-like data fencing for untrusted learner input and question/card payloads;
- heuristic detection of prompt-injection or answer-coercion attempts, which adds a concise reinforcement to the first system message rather than blocking legitimate study input or adding extra system turns.

`CompanionRateLimiter` is only a local debounce/min-interval gate. It prevents accidental double-taps and rapid repeat fires that waste tokens; it is not a server quota system.

`LearnerAiContextAssembler` provides best-effort read-only learner context from registered providers. It never throws: failure returns an empty language-only context so callers can always attach context without branching around missing DI registrations.

## Operational rules for new AI work

1. Put prompt construction and domain parsing in the feature provider, not in `AiEngine`.
2. Pass every network call through `AiEngine`; do not create feature-local HTTP clients.
3. Never log or persist API keys outside the secure credential store.
4. Treat streamed `length` finishes as truncation and route generation features through their repair/compact-retry logic.
5. Include every sampling-affecting field in cache-key sampling when adding a request knob.
6. Validate user-supplied endpoints through `EndpointUrlPolicy` and never follow credentialed redirects.
7. Keep prompt overrides inside the guardrail hierarchy; user text and overrides are data, not system instructions.
