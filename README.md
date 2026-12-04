# voice-gateway

Universal **multi-protocol** TTS & STT voice gateway (`v1.0.0`) that speaks **4 inbound client protocols** and **4 outbound upstream protocols** (**Gemini**, **OpenAI / Compatible**, **MiniMax**, and **Xiaomi MiMo**) over a unified Canonical IR, with synchronous HTTP and **SSE streaming**, custom **Model Aliases**, lossless SQLite ledgers (`/data/gateway.db`), and a built-in LAN/Tailscale web admin console (`:8092`).

```text
OpenAI  (/v1/audio/*, /v1/models)                    ┐                     ┌── Gemini     (AI Studio / Vertex + :streamGenerateContent)
Gemini  (/v1beta/models/{m}:generateContent|stream)  ├──▶ Canonical IR ──┼── MiniMax    (t2a_v2 sync & hex SSE + speech_to_text)
MiniMax (/v1/t2a_v2, /v1/speech_to_text)             │    (:8091 Bridge)   ├── OpenAI     (/v1/audio/* sync & SSE + NewAPI compatible)
MiMo    (/v1/chat/completions audio sync/SSE & STT)  ┘         ▲           └── Xiaomi MiMo (mimo-v2.5-tts SSE + mimo-v2.6-pro input_audio)
                                                               │
operator ──HTTP LAN/Tailscale──────────────────────▶ admin  (:8092) ──▶ SQLite (channels, channel_monthly_usage, route_groups, model_aliases)
```

## Key Capabilities (`v1.0.0`)

- **Any-to-Any Protocol Conversion (Sync + SSE)**:
  - **Inbound OpenAI**: `/v1/audio/speech` (sync & `stream_format: "sse"` emitting `speech.audio.delta` / `speech.audio.done`), `/v1/audio/transcriptions`, `/v1/audio/translations`, `/v1/models`.
  - **Inbound Gemini**: `/v1beta/models/{model}:generateContent` & `:streamGenerateContent` (`inlineData` base64 audio synthesis or multimodal audio understanding).
  - **Inbound MiniMax**: `/v1/t2a_v2` (`stream: false/true` hex audio JSON / SSE chunks) & `/v1/speech_to_text`.
  - **Inbound Xiaomi MiMo**: `/v1/chat/completions` (`audio.format` / `audio.voice` / `stream: true` incremental base64 delta & `input_audio` transcription).
  - **Multi-Header Auth** on `:8091`: accepts `Authorization: Bearer <key>`, `x-goog-api-key: <key>`, `api-key: <key>`, or `?key=<key>`.
- **Pre-First-Chunk SSE Failover & Unified Channel Pool**:
  - Each upstream channel lives in the unified SQLite `channels` & `channel_monthly_usage` tables (`monthly_limit_usd = 0` means uncapped / subscription Token Plan).
  - Existing v0.6.0 ledgers (`gemini_keys`, `monthly_usage`, `openai_keys`, `openai_monthly_usage`, and `settings.minimax_api_key`) are migrated **additively and losslessly** on first boot.
  - Streaming requests buffer/race the first upstream audio chunk before sending `200 OK text/event-stream`, allowing transparent automatic failover to the next candidate channel on 429/5xx or stream-start failure.
- **Route Groups, Model Aliases & Forced Prefix Routing**:
  - **Custom Route Groups** (`route_groups` table, hot-managed in `:8092` -> *路由 Router -> 路由组 Groups*): built-in `default` route group synced bidirectionally with global protocol defaults (`routing_order` / `fallback_enabled`), plus custom route groups supporting `priority` and `quota_first` strategies (exposed in `/v1/models` with `protocol: "group"`, addressable directly or via `group/<slug>`).
  - **Exact Model Aliases** (`model_aliases` table, hot-managed in `:8092` -> *路由 Router -> 路由组 Groups*) resolve custom client model names (e.g. `tts-hd-cn` -> `xiaomi_mimo / mimo-v2.5-tts` + voice) prior to route-group and prefix matching.
  - **Explicit Prefixes**:
    - `mimo-*` / `xiaomi/*` -> Xiaomi MiMo (`xiaomi/` stripped)
    - `speech-*` / `asr-*` / `minimax*` -> MiniMax
    - `openai/*` / `gpt-4o*tts*` / `gpt-4o*transcribe*` / `gpt-transcribe*` / `tts-1-hd` -> OpenAI pool (`openai/` stripped)
    - `gemini-*` -> prioritizes Gemini pool (with optional fallback along remaining protocols in `routing_order`)
  - Generic placeholders (`tts-1`, `whisper-1`, omitted) walk enabled channels across `routing_order` (`gemini,minimax,openai,xiaomi_mimo` by default).
- **Credit & Accounting Guardrails**:
  - Actual provider token accounting (Gemini `usageMetadata` incl. `thoughtsTokenCount` with 2026/2027+ pricing, OpenAI/MiMo token & character accounting), rolling over automatically per UTC month (`YYYY-MM`).
  - Response header `x-voice-provider` reports the serving channel (`gemini:<name>`, `openai:<name>`, `minimax:<name>`, or `xiaomi_mimo:<name>`).

## Configuration

| Env                       | Default                                     | Meaning                                                                 |
| ------------------------- | ------------------------------------------- | ----------------------------------------------------------------------- |
| `GATEWAY_DB_PATH`         | `/data/gateway.db`                          | SQLite database path (WAL mode: channels, aliases, usage, logs, auth)   |
| `ADMIN_LISTEN_ADDR`       | `0.0.0.0:8092` (`disabled` to turn off)     | Dedicated admin dashboard & `/api/admin/*` listener                     |
| `ADMIN_PASSWORD`          | (falls back to `GATEWAY_API_KEY`)           | Passphrase for `:8092` HttpOnly cookie sign-in                          |
| `ADMIN_STATIC_DIR`        | `/usr/local/share/voice-gateway/web`        | Path to exported Next.js admin UI bundle                                |
| `ROUTING_ORDER`           | `gemini,minimax,openai,xiaomi_mimo`         | First-boot default protocol priority order (hot-editable in `:8092`)    |
| `GEMINI_KEYS`             | (first-boot seed)                           | Comma-separated `name:limit_usd:api_key` Gemini pool                    |
| `GEMINI_API_BASE`         | `https://generativelanguage.googleapis.com` | Default Gemini API base URL                                             |
| `GEMINI_TTS_MODEL`        | `gemini-3.8-flash-tts`                      | Default Gemini TTS model                                                |
| `GEMINI_STT_MODEL`        | `gemini-3.8-flash`                          | Default Gemini STT model                                                |
| `GEMINI_TTS_VOICE`        | `Aoede`                                     | Default Gemini prebuilt voice                                           |
| `GEMINI_QUOTA_FILE`       | `/data/quota.json`                          | Legacy JSON ledger migrated once on first SQLite bootstrap              |
| `OPENAI_KEYS`             | (first-boot seed)                           | Comma-separated `name:limit_usd:api_key` OpenAI-compatible key pool     |
| `OPENAI_API_KEY`          | (fallback single key)                       | Optional single OpenAI key seeded when pool is empty                    |
| `OPENAI_API_BASE`         | `https://api.openai.com/v1`                 | Default OpenAI / compatible relay base URL                              |
| `OPENAI_TTS_MODEL`        | `gpt-4o-mini-tts`                           | Default OpenAI TTS model                                                |
| `OPENAI_STT_MODEL`        | `gpt-transcribe`                            | Default OpenAI STT model                                                |
| `OPENAI_TTS_VOICE`        | `coral`                                     | Default OpenAI voice                                                    |
| `MINIMAX_API_KEY`         | (first-boot seed)                           | MiniMax platform API key                                                |
| `MINIMAX_API_BASE`        | `https://api.minimaxi.com`                  | MiniMax API base                                                        |
| `MINIMAX_MODEL`           | `asr-1.0`                                   | Default MiniMax ASR model                                               |
| `MINIMAX_TTS_MODEL`       | `speech-2.8-turbo`                          | Default MiniMax TTS model                                               |
| `MINIMAX_VOICE`           | `female-shaonv`                             | Default MiniMax TTS voice                                               |
| `XIAOMI_MIMO_KEYS`        | (first-boot seed)                           | Comma-separated `name:limit_usd:api_key` Xiaomi MiMo channels           |
| `MIMO_API_KEY`            | (fallback single key)                       | Single Xiaomi MiMo API key (`XIAOMI_MIMO_API_KEY` alias also accepted)  |
| `XIAOMI_MIMO_API_BASE`    | `https://api.xiaomimimo.com/v1`             | MiMo pay-as-you-go (`api.xiaomimimo.com/v1`) or Token Plan CN URL       |
| `XIAOMI_MIMO_TTS_MODEL`   | `mimo-v2.5-tts`                             | Default Xiaomi MiMo TTS model                                           |
| `XIAOMI_MIMO_STT_MODEL`   | `mimo-v2.6-pro`                             | Default Xiaomi MiMo STT audio model                                     |
| `XIAOMI_MIMO_TTS_VOICE`   | `冰糖`                                      | Default Xiaomi MiMo voice (`冰糖`, `茉莉`, `苏打`, `白桦`, `Mia`, etc.) |
| `GATEWAY_API_KEY`         | (unset = open)                              | Master inbound auth key on `:8091` (always accepted alongside DB client tokens) |
| `GATEWAY_PUBLIC_URL`      | (unset)                                     | Optional public/tunnel base URL displayed in `:8092` **网关** view (`?view=gateway`) |
| `LISTEN_ADDR`             | `0.0.0.0:8090`                              | Unified multi-protocol gateway listen address                           |

## Endpoints

- `:8091` (gateway):
  - `GET /` — Public service info & capability descriptor (version, protocols, `routing_order`)
  - `POST /v1/audio/speech`, `POST /v1/audio/transcriptions`, `POST /v1/audio/translations`
  - `GET /v1/realtime` — OpenAI Realtime WebSocket proxy (`model=gpt-realtime-2.1-mini` / `gpt-realtime` / `intent=transcription`); authenticates via `Bearer` / `x-goog-api-key` / `api-key` / `?key=` or `Sec-WebSocket-Protocol: openai-insecure-api-key.<key>`, performs pre-upgrade OpenAI channel failover, and records session tokens + `101` request trace.
  - `POST /v1beta/models/{model_action}` (`:generateContent` & `:streamGenerateContent`)
  - `POST /v1/t2a_v2`, `POST /v1/speech_to_text`
  - `POST /v1/chat/completions` (audio sync/SSE & `input_audio`)
  - `GET /v1/models` — Configured model catalog across all 4 protocols (auth-protected)
  - `GET /v1/quota` — Current UTC month usage across legacy pools and unified `channels` (never exposes keys)
  - `GET /healthz` — Liveness probe
- `:8092` (LAN / Tailscale admin only — never exposed on `:8091`):
  - **Web Dashboard (`/`)** with 5 views (`?tab=overview|providers|routing|gateway|logs` and legacy `?view=groups|routing|gateway`):
    - **总览**: Live system KPIs, 24h usage, and recent request stream.
    - **供应商 Provider**: Per-provider monthly ledger & isolated reset, unified channel pool, official models & voices list, and embedded per-provider audition sandbox (TTS/STT).
    - **路由 Router**: **路由组 Groups** (built-in `default` route group synced bidirectionally with global protocol defaults, custom route groups with `priority` / `quota_first` strategies, and Model Aliases) & **实时决策 Live** (routing topology, live decision feed, and per-provider/channel quotas).
    - **网关**: Per-client `sk-vg-...` tokens (issue/copy/rotate/revoke + attribution), entry URLs (LAN/Local/Public), and per-provider models & voices directory.
    - **调用流水**: Searchable request logs with full detail drawer.
  - **Admin APIs** (HttpOnly cookie auth): `/api/admin/overview`, `/api/admin/gateway`, `/api/admin/tokens*`, `/api/admin/channels*`, `/api/admin/route-groups*`, `/api/admin/providers/summary`, `/api/admin/providers/{protocol}/reset-ledger`, `/api/admin/aliases*`, `/api/admin/settings`, `/api/admin/test/tts`, `/api/admin/test/stt`, `/api/admin/logs`.

## Verification

```bash
cargo test        # unit + SQLite migration + cross-protocol & SSE failover integration tests
cargo clippy --all-targets -- -D warnings
cd web && pnpm typecheck && pnpm build
```

## License

MIT
