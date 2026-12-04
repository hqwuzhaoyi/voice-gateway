# voice-gateway

OpenAI-compatible speech endpoints (`/v1/audio/transcriptions`, `/v1/audio/translations`, `/v1/audio/speech`, `/v1/models`) backed by three configurable upstream channels — **Gemini** (multi-key credit-capped pool), **MiniMax** (`asr-1.0` / `speech-2.8-turbo`), and **OpenAI / OpenAI-compatible** (multi-key pool with optional per-key `api_base`) — plus a built-in LAN/Tailscale web admin console (`:8092`) backed by SQLite (`v0.6.0`).

```text
client ──POST /v1/audio/*────────▶ bridge (:8091) ──▶ routing_order (default: Gemini ──▶ MiniMax ──▶ OpenAI)
client ──GET  /v1/models─────────▶ bridge (:8091) ──▶ configured Gemini / MiniMax / OpenAI model catalog
operator ──HTTP LAN/Tailscale────▶ admin  (:8092) ──▶ SQLite (/data/gateway.db) ◀── hot-reload
```

## Routing, Single-Source SQLite & Credit Guardrails

- **SQLite single source of truth (`GATEWAY_DB_PATH`)**: On first boot, environment variables and any existing `GEMINI_QUOTA_FILE` (`/data/quota.json`) ledger are imported into SQLite (`/data/gateway.db`, WAL mode) idempotently (leaving `quota.json` intact as backup). Additive migrations preserve existing production ledgers and settings; subsequent edits from `:8092` hot-reload without restarting the container.
- **Configurable default channel chain (`ROUTING_ORDER`)**: Default `gemini,minimax,openai` (draggable live in `:8092`). When `model` is omitted or uses generic OpenAI SDK placeholders (`tts-1`, `whisper-1`), requests walk enabled providers in `routing_order` and fall back automatically when `fallback_enabled` is true.
- **Explicit model override**:
  - `model` starting with `speech-`, `asr-`, or `minimax` routes directly to MiniMax.
  - `model` matching `openai/*`, `gpt-4o*tts*`, `gpt-4o*transcribe*`, or `tts-1-hd` routes directly to the OpenAI pool (`openai/` prefix is stripped before forwarding).
  - `model` starting with `gemini-` prioritizes the Gemini pool (with optional fallback along remaining providers in `routing_order`).
- **Credit-only budget enforcement**:
  - Gemini spend uses actual `usageMetadata` (including `thoughtsTokenCount` and year-aware 2026 vs 2027+ pricing); OpenAI STT uses returned token/duration usage (falling back to character/size estimates for TTS).
  - Ledgers automatically roll over on UTC month change (`YYYY-MM`).
  - Response header `x-voice-provider` indicates which backend served the request (`gemini:<name>`, `openai:<name>`, or `minimax`).

## Configuration

| Env                   | Default                                            | Meaning                                                                  |
| --------------------- | -------------------------------------------------- | ------------------------------------------------------------------------ |
| `GATEWAY_DB_PATH`     | `/data/gateway.db`                                 | SQLite database path (config, keys, ledger, logs, sessions)              |
| `ADMIN_LISTEN_ADDR`   | `0.0.0.0:8092` (`disabled` to turn off)            | Dedicated admin dashboard & `/api/admin/*` listener                      |
| `ADMIN_PASSWORD`      | (falls back to `GATEWAY_API_KEY`)                  | Passphrase for `:8092` HttpOnly cookie sign-in                           |
| `ADMIN_STATIC_DIR`    | `/usr/local/share/voice-gateway/web`               | Path to exported Next.js admin UI bundle                                 |
| `ROUTING_ORDER`       | `gemini,minimax,openai`                            | First-boot default provider priority order (hot-editable in `:8092`)     |
| `GEMINI_KEYS`         | (first-boot seed)                                  | Comma-separated `name:limit_usd:api_key` priority list                   |
| `GEMINI_API_BASE`     | `https://generativelanguage.googleapis.com`        | Gemini API base URL                                                      |
| `GEMINI_TTS_MODEL`    | `gemini-3.8-flash-tts`                             | Default Gemini TTS model                                                 |
| `GEMINI_STT_MODEL`    | `gemini-3.8-flash`                                 | Default Gemini STT model                                                 |
| `GEMINI_TTS_VOICE`    | `Aoede`                                            | Default Gemini prebuilt voice for non-Gemini voice names                 |
| `GEMINI_QUOTA_FILE`   | `/data/quota.json`                                 | Legacy JSON ledger migrated once on first SQLite bootstrap               |
| `OPENAI_KEYS`         | (first-boot seed)                                  | Comma-separated `name:limit_usd:api_key` OpenAI-compatible key pool      |
| `OPENAI_API_KEY`      | (fallback single key)                              | Optional single OpenAI key seeded as `default` ($20/mo) when pool empty  |
| `OPENAI_API_BASE`     | `https://api.openai.com/v1`                        | Default OpenAI / compatible relay base URL (`/v1` normalized)            |
| `OPENAI_TTS_MODEL`    | `gpt-4o-mini-tts`                                  | Default OpenAI TTS model                                                 |
| `OPENAI_STT_MODEL`    | `gpt-4o-mini-transcribe`                           | Default OpenAI STT model                                                 |
| `OPENAI_TTS_VOICE`    | `coral`                                            | Default OpenAI voice for foreign/unset voice names                       |
| `MINIMAX_API_KEY`     | (first-boot seed)                                  | MiniMax platform API key                                                 |
| `MINIMAX_API_BASE`    | `https://api.minimaxi.com`                         | MiniMax API base                                                         |
| `MINIMAX_MODEL`       | `asr-1.0`                                          | Upstream MiniMax ASR model                                               |
| `MINIMAX_TTS_MODEL`   | `speech-2.8-turbo`                                 | Upstream MiniMax TTS model                                               |
| `MINIMAX_VOICE`       | `female-shaonv`                                    | Default MiniMax TTS voice                                                |
| `GATEWAY_API_KEY`     | (unset = open)                                     | Require inbound `Authorization: Bearer` on `:8091`                       |
| `LISTEN_ADDR`         | `0.0.0.0:8090`                                     | OpenAI-compatible gateway listen address                                 |

## Endpoints

- `:8091` (gateway):
  - `POST /v1/audio/transcriptions` / `/v1/audio/translations`
  - `POST /v1/audio/speech`
  - `GET /v1/models` — Protected by `GATEWAY_API_KEY`; returns OpenAI model catalog across all configured channels.
  - `GET /v1/quota` — Protected by `GATEWAY_API_KEY`; returns current UTC month, pricing year, `routing_order`, and per-key spend/remaining budget for Gemini and OpenAI pools (never exposes API keys).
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
