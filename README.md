# voice-gateway

OpenAI-compatible speech endpoints (`/v1/audio/transcriptions`, `/v1/audio/translations`, `/v1/audio/speech`) backed by **Gemini** (multi-key credit-capped pool) with automatic fallback to **MiniMax** (`asr-1.0` / `speech-2.8-turbo`), plus a built-in LAN/Tailscale web admin console (`:8092`) backed by SQLite (`v0.5.0`).

```text
client ──POST /v1/audio/transcriptions──▶ bridge (:8091) ──▶ Gemini pool (priority ordered)
                                                       └──(cap hit / error / asr-*)──▶ MiniMax asr-1.0

client ──POST /v1/audio/speech──────────▶ bridge (:8091) ──▶ Gemini pool (priority ordered)
                                                       └──(cap hit / error / speech-*)──▶ MiniMax speech-2.8-turbo

operator ──HTTP LAN/Tailscale───────────▶ admin (:8092)  ──▶ SQLite (/data/gateway.db) ◀── hot-reload
```

## Routing, Single-Source SQLite & Credit Guardrails

- **SQLite single source of truth (`GATEWAY_DB_PATH`)**: On first boot, environment variables and any existing `GEMINI_QUOTA_FILE` (`/data/quota.json`) ledger are imported into SQLite (`/data/gateway.db`, WAL mode) idempotently (leaving `quota.json` intact as backup). Subsequent edits from the `:8092` admin UI take effect immediately without restarting the container.
- **Default routing**: Both TTS and STT try enabled Gemini keys in configured priority order. When all Gemini keys reach their monthly USD cap or fail, requests automatically fall back to MiniMax (unless fallback is disabled in settings).
- **Explicit model override**:
  - `model` starting with `speech-`, `asr-`, or `minimax` routes directly to MiniMax.
  - `model` starting with `gemini-` uses that specific Gemini model (still falling back to MiniMax if exhausted/failing).
- **Credit-only budget enforcement**:
  - Actual token spend is computed from Gemini `usageMetadata` (including `thoughtsTokenCount` and year-aware 2026 vs 2027+ pricing) and persisted to SQLite.
  - Ledgers automatically roll over on UTC month change (`YYYY-MM`).
  - Response header `x-voice-provider` indicates which backend served the request (`gemini:<name>` or `minimax`).

## Configuration

| Env                   | Default                                            | Meaning                                                       |
| --------------------- | -------------------------------------------------- | ------------------------------------------------------------- |
| `GATEWAY_DB_PATH`     | `/data/gateway.db`                                 | SQLite database path (config, keys, ledger, logs, sessions)   |
| `ADMIN_LISTEN_ADDR`   | `0.0.0.0:8092` (`disabled` to turn off)            | Dedicated admin dashboard & `/api/admin/*` listener           |
| `ADMIN_PASSWORD`      | (falls back to `GATEWAY_API_KEY`)                  | Passphrase for `:8092` HttpOnly cookie sign-in                |
| `ADMIN_STATIC_DIR`    | `/usr/local/share/voice-gateway/web`               | Path to exported Next.js admin UI bundle                      |
| `GEMINI_KEYS`         | (first-boot seed)                                  | Comma-separated `name:limit_usd:api_key` priority list        |
| `GEMINI_API_BASE`     | `https://generativelanguage.googleapis.com`        | Gemini API base URL                                           |
| `GEMINI_TTS_MODEL`    | `gemini-3.8-flash-tts`                             | Default Gemini TTS model                                      |
| `GEMINI_STT_MODEL`    | `gemini-3.8-flash`                                 | Default Gemini STT model                                      |
| `GEMINI_TTS_VOICE`    | `Aoede`                                            | Default Gemini prebuilt voice for non-Gemini voice names      |
| `GEMINI_QUOTA_FILE`   | `/data/quota.json`                                 | Legacy JSON ledger migrated once on first SQLite bootstrap    |
| `MINIMAX_API_KEY`     | (first-boot seed)                                  | MiniMax platform API key (fallback / explicit MiniMax target) |
| `MINIMAX_API_BASE`    | `https://api.minimaxi.com`                         | MiniMax API base                                              |
| `MINIMAX_MODEL`       | `asr-1.0`                                          | Upstream MiniMax ASR model                                    |
| `MINIMAX_TTS_MODEL`   | `speech-2.8-turbo`                                 | Upstream MiniMax TTS model                                    |
| `MINIMAX_VOICE`       | `female-shaonv`                                    | Default MiniMax TTS voice                                     |
| `GATEWAY_API_KEY`     | (unset = open)                                     | Require inbound `Authorization: Bearer` on `:8091`            |
| `LISTEN_ADDR`         | `0.0.0.0:8090`                                     | OpenAI-compatible gateway listen address                      |

## Endpoints

- `:8091` (gateway):
  - `POST /v1/audio/transcriptions` / `/v1/audio/translations`
  - `POST /v1/audio/speech`
  - `GET /v1/quota` — Protected by `GATEWAY_API_KEY`; returns current UTC month, pricing year, and per-key spend/remaining budget (never exposes API keys).
  - `GET /healthz` — liveness.
- `:8092` (LAN / Tailscale admin only — never exposed on `:8091`):
  - Web dashboard (`/`) + `/api/admin/*` endpoints protected by passphrase session cookie (`ADMIN_PASSWORD` or `GATEWAY_API_KEY`).

## Tests

```bash
cargo test        # unit + router + SQLite + admin isolation tests
cargo clippy --all-targets -- -D warnings
cd web && pnpm typecheck && pnpm build
```

## License

MIT
