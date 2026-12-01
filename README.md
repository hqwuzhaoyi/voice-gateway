# voice-gateway

OpenAI-compatible speech endpoints (`/v1/audio/transcriptions`, `/v1/audio/translations`, `/v1/audio/speech`) backed by **Gemini** (multi-key credit-capped pool) with automatic fallback to **MiniMax** (`asr-1.0` / `speech-2.8-turbo`) behind one Rust + Tokio service.

```text
client ──POST /v1/audio/transcriptions──▶ bridge ──▶ Gemini pool (ultra → pro, credit-capped)
                                               └──(cap hit / error / asr-*)──▶ MiniMax asr-1.0

client ──POST /v1/audio/speech──────────▶ bridge ──▶ Gemini pool (ultra → pro, credit-capped)
                                               └──(cap hit / error / speech-*)──▶ MiniMax speech-2.8-turbo
```

## Routing & Credit-Only Guardrails

- **Default routing**: Both TTS and STT try configured `GEMINI_KEYS` in order (`ultra` first, then `pro`). When all Gemini keys reach their monthly USD cap or fail, requests automatically fall back to MiniMax.
- **Explicit model override**:
  - `model` starting with `speech-`, `asr-`, or `minimax` routes directly to MiniMax.
  - `model` starting with `gemini-` uses that specific Gemini model (still falling back to MiniMax if exhausted/failing).
- **Credit-only budget enforcement**:
  - Each key in `GEMINI_KEYS` has a monthly USD limit (`name:limit_usd:api_key`, e.g. `ultra:38.0:...,pro:9.5:...` leaving a 5% safety margin on $40 / $10 monthly credits).
  - Actual token spend is computed from Gemini `usageMetadata` (including `thoughtsTokenCount` and year-aware 2026 vs 2027+ pricing) and persisted atomically to `GEMINI_QUOTA_FILE`.
  - Ledgers automatically roll over on UTC month change (`YYYY-MM`).
  - Response header `x-voice-provider` indicates which backend served the request (`gemini:<name>` or `minimax`).

## Configuration

| Env                   | Default                                    | Meaning                                                       |
| --------------------- | ------------------------------------------ | ------------------------------------------------------------- |
| `GEMINI_KEYS`         | (optional if `MINIMAX_API_KEY` set)        | Comma-separated `name:limit_usd:api_key` priority list        |
| `GEMINI_API_BASE`     | `https://generativelanguage.googleapis.com`| Gemini API base URL                                           |
| `GEMINI_TTS_MODEL`    | `gemini-3.8-flash-tts`                     | Default Gemini TTS model                                      |
| `GEMINI_STT_MODEL`    | `gemini-3.8-flash`                         | Default Gemini STT model                                      |
| `GEMINI_TTS_VOICE`    | `Aoede`                                    | Default Gemini prebuilt voice for non-Gemini voice names      |
| `GEMINI_QUOTA_FILE`   | (unset = in-memory only; `/data/quota.json` in Docker) | Persistent JSON ledger path                      |
| `MINIMAX_API_KEY`     | (optional if `GEMINI_KEYS` set)            | MiniMax platform API key (fallback / explicit MiniMax target) |
| `MINIMAX_API_BASE`    | `https://api.minimaxi.com`                 | MiniMax API base                                              |
| `MINIMAX_MODEL`       | `asr-1.0`                                  | Upstream MiniMax ASR model                                    |
| `MINIMAX_TTS_MODEL`   | `speech-2.8-turbo`                         | Upstream MiniMax TTS model                                    |
| `MINIMAX_VOICE`       | `female-shaonv`                            | Default MiniMax TTS voice                                     |
| `GATEWAY_API_KEY`     | (unset = open)                             | Require inbound `Authorization: Bearer`                       |
| `LISTEN_ADDR`         | `0.0.0.0:8090`                             | Listen address                                                |

## Endpoints

- `POST /v1/audio/transcriptions` — OpenAI multipart format (`file` required; `model`, `language`, `prompt`, `response_format` supported). Returns `{"text": "..."}` or `verbose_json`.
- `POST /v1/audio/translations` — same handler.
- `POST /v1/audio/speech` — OpenAI TTS JSON format (`input` required; `model`, `voice`, `speed`, `response_format` ∈ `mp3|wav|flac|pcm|opus`). Dynamically transcodes Gemini `audio/wav` or `audio/L16` PCM (and MiniMax `mp3` for `opus`) via `ffmpeg`.
- `GET /v1/quota` — Protected by `GATEWAY_API_KEY`; returns current UTC month, pricing year, and per-key spend/remaining budget (never exposes API keys).
- `GET /healthz` — liveness.

## Tests

```bash
cargo test        # unit + router tests incl. mock-upstream end-to-end
cargo clippy --all-targets
```

## License

MIT
