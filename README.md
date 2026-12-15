<h1 align="center">
  <img src="docs/assets/logo.svg" alt="voice-gateway" width="44" valign="middle" /> voice-gateway
</h1>

<p align="center">
  <a href="https://github.com/hqwuzhaoyi/voice-gateway"><img src="https://img.shields.io/github/stars/hqwuzhaoyi/voice-gateway?style=flat&amp;label=%E2%98%85&amp;color=111113" alt="GitHub stars" /></a>
  <a href="https://github.com/hqwuzhaoyi/voice-gateway/actions/workflows/ci.yml"><img src="https://github.com/hqwuzhaoyi/voice-gateway/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <img src="https://img.shields.io/badge/license-MIT-111113?style=flat" alt="License: MIT" />
  <img src="https://img.shields.io/badge/Rust%20%2B%20Next.js-v1.0.0-3f3f46?style=flat" alt="Stack: Rust + Next.js v1.0.0" />
  <a href="https://github.com/hqwuzhaoyi/voice-gateway/pkgs/container/voice-gateway"><img src="https://img.shields.io/badge/GHCR-voice--gateway-4493F8?style=flat" alt="Container Image on GHCR" /></a>
</p>

<p align="center">
  <sub><strong>English</strong> · <a href="docs/readme/README.zh-CN.md">简体中文</a></sub>
</p>

<h2 align="center">One speech gateway for every voice protocol.</h2>

<p align="center">
  Universal multi-protocol TTS, STT, and Realtime WebSocket gateway (`v1.0.0`) written in Rust with a built-in Next.js admin console. Accept requests in OpenAI, Gemini, MiniMax, or Xiaomi MiMo formats and route seamlessly across upstream channels with quota guardrails, automatic failover, and SQLite ledgers.
</p>

<h3 align="center"><a href="#quick-start"><ins>Quick Start</ins></a> &nbsp;·&nbsp; <a href="#features"><ins>Features</ins></a> &nbsp;·&nbsp; <a href="#protocols--architecture"><ins>Protocols</ins></a> &nbsp;·&nbsp; <a href="#endpoints"><ins>Endpoints</ins></a></h3>

<p align="center">
  <img src="docs/assets/hero-overview.png" alt="voice-gateway Overview console showing monthly spend, 14-day trend chart, channel health strip, and recent requests" width="960" />
</p>

---

## Features

<table>
<tr>
<td width="46%" valign="middle">

### Per-Provider Pools & Live Sandbox

Inspect per-provider monthly spend, manage priority-ordered API key pools with optional USD monthly caps (`0` = uncapped for token plans), browse supported models and voices, and test **HTTP Speech**, **OpenAI Realtime WS (`/v1/realtime`)** live PCM16 streaming, and mic/file **STT** directly in the built-in sandbox.

</td>
<td width="54%">
  <img src="docs/assets/feature-providers.png" alt="Providers view with OpenAI pool monthly ledger, channel pool, models & voices catalog, and HTTP/Realtime WebSocket sandbox" width="100%" />
</td>
</tr>
<tr>
<td width="46%" valign="middle">

### Route Groups, Aliases & Failover

Define global protocol defaults inside the built-in `default` route group, create custom groups with `priority` or `quota_first` strategies (exposed in `/v1/models` as `group/<slug>`), and map custom aliases like `tts-hd-cn` to exact models and voices. SSE streams buffer/race the first upstream audio chunk for transparent failover on `429` or `5xx`.

</td>
<td width="54%">
  <img src="docs/assets/feature-router.png" alt="Router view showing Default Route Group, custom quota_first CN Low-Latency group, and Model Aliases" width="100%" />
</td>
</tr>
<tr>
<td width="46%" valign="middle">

### Multi-Token Gateway & Quick Onboarding

Issue, copy, rotate, or revoke per-client `sk-vg-...` API keys with isolated daily and monthly request, token, and cost attribution. Switch between LAN, local, and custom public tunnel URLs and copy ready-to-run `curl` / Realtime WebSocket snippets with one click.

</td>
<td width="54%">
  <img src="docs/assets/feature-gateway.png" alt="Gateway view displaying copyable OpenAI/Gemini/MiniMax/Realtime URLs, client sk-vg tokens, and Quick Connect snippets" width="100%" />
</td>
</tr>
<tr>
<td width="46%" valign="middle">

### Request Traces, Dark Mode & Bilingual UI

Filter searchable TTS, STT, and `101 WS` Realtime request logs by protocol, channel, or status, and open any row to inspect the multi-hop upstream attempt trace. Built with a collapsible sidebar, `⌘K` command palette, light/dark themes, and instant `EN / 中文` switching.

</td>
<td width="54%">
  <img src="docs/assets/feature-logs-dark.png" alt="Logs view in dark mode displaying TTS, REALTIME 101 WS, and STT request records with Fallback and status badges" width="100%" />
</td>
</tr>
</table>

---

## Protocols & Architecture

<p align="center">
  <kbd>OpenAI Audio &amp; SSE</kbd> &nbsp;
  <kbd>OpenAI Realtime WS</kbd> &nbsp;
  <kbd>Google Gemini</kbd> &nbsp;
  <kbd>MiniMax t2a_v2 &amp; ASR</kbd> &nbsp;
  <kbd>Xiaomi MiMo</kbd>
</p>

```text
OpenAI   (/v1/audio/*, /v1/models, /v1/realtime WS)  ┐                     ┌── Gemini      (AI Studio / Vertex + :streamGenerateContent)
Gemini   (/v1beta/models/{m}:generateContent|stream) ├──▶ Canonical IR ──┼── MiniMax     (t2a_v2 sync & hex SSE + speech_to_text)
MiniMax  (/v1/t2a_v2, /v1/speech_to_text)            │    (:8091 Bridge)   ├── OpenAI      (/v1/audio/transcriptions + /v1/realtime WS + compat relays)
MiMo     (/v1/chat/completions audio sync/SSE & STT) ┘         ▲           └── Xiaomi MiMo (mimo-v2.5-tts SSE + mimo-v2.6-pro input_audio)
                                                               │
operator ── HTTP LAN / Tailscale ──────────────────▶ Admin   (:8092) ──▶ SQLite WAL (channels, ledger, route_groups, model_aliases, gateway_tokens)
```

### Routing Precedence

1. **Exact Model Alias** (`model_aliases` table) — resolves custom client names (e.g. `tts-hd-cn`) to a target protocol, upstream model, and voice before any other rule.
2. **Route Groups** (`route_groups` table) — `group/<slug>` or `<slug>` dispatches using the group's `priority` or `quota_first` strategy and member overrides.
3. **Explicit Provider Prefixes**:
   - `mimo-*` or `xiaomi/*` -> Xiaomi MiMo (`xiaomi/` stripped)
   - `speech-*`, `asr-*`, or `minimax*` -> MiniMax
   - `openai/*`, `gpt-4o*transcribe*`, `gpt-transcribe*`, or `gpt-realtime*` -> OpenAI pool (`openai/` stripped; `openai/*` TTS only targets channels with `tts` capability enabled for compatible relays)
   - `gemini-*` -> prioritizes Gemini pool with optional cross-protocol fallback
4. **Default Chain** — inbound OpenAI TTS compatibility placeholders (`tts-1`, `tts-1-hd`, `gpt-4o-mini-tts` including snapshots), `whisper-1`, or omitted `model` follow the `default` route group order (`gemini -> minimax -> openai -> xiaomi_mimo` by default). Official OpenAI channels default to `stt` capability only (while keeping `/v1/realtime` active), so TTS routes to Gemini / MiniMax / Xiaomi MiMo automatically. Responses include `x-voice-provider` (`<protocol>:<channel>`).

---

## Quick Start

### Docker (GHCR)

```bash
docker run -d \
  --name voice-gateway \
  -p 8091:8090 \
  -p 127.0.0.1:8092:8092 \
  -v voice-gateway-data:/data \
  -e GATEWAY_API_KEY="replace-with-master-key" \
  -e ADMIN_PASSWORD="replace-with-admin-pass" \
  ghcr.io/hqwuzhaoyi/voice-gateway:main
```

Then open `http://127.0.0.1:8092/` to add upstream provider keys, configure route groups, and issue per-client `sk-vg-...` tokens.

### Docker Compose

```bash
cp .env.example .env   # set GATEWAY_API_KEY / ADMIN_PASSWORD and optional seed keys
docker compose up -d --build
```

The included [docker-compose.yml](docker-compose.yml) exposes the gateway on host port `:8091` (mapped to container `:8090`), the admin console on `:8092`, and persists `/data/gateway.db` inside `voice-gateway-data`.

### Examples

```bash
# OpenAI-compatible TTS
curl -sS -X POST http://127.0.0.1:8091/v1/audio/speech \
  -H "Authorization: Bearer $GATEWAY_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model":"tts-1","voice":"coral","input":"Hello from voice-gateway","response_format":"mp3"}' \
  --output speech.mp3

# OpenAI-compatible STT
curl -sS -X POST http://127.0.0.1:8091/v1/audio/transcriptions \
  -H "Authorization: Bearer $GATEWAY_API_KEY" \
  -F "file=@speech.mp3" \
  -F "model=whisper-1"
```

Authentication on `:8091` accepts `Authorization: Bearer <key>`, `x-goog-api-key: <key>`, `api-key: <key>`, `?key=<key>`, or WebSocket `Sec-WebSocket-Protocol: openai-insecure-api-key.<key>`.

---

## Endpoints

- **Gateway (`:8091` host / `:8090` container)**
  - `GET /` — Public service info & capability descriptor (version, protocols, `routing_order`)
  - `POST /v1/audio/speech` — OpenAI sync (`mp3`, `wav`, `opus`, `pcm`) & SSE (`stream_format: "sse"`)
  - `POST /v1/audio/transcriptions`, `POST /v1/audio/translations` — OpenAI STT
  - `GET /v1/realtime` — OpenAI Realtime WebSocket proxy with pre-upgrade channel failover & `101` tracing
  - `POST /v1beta/models/{model}:generateContent` & `:streamGenerateContent` — Gemini TTS/STT ingress
  - `POST /v1/t2a_v2`, `POST /v1/speech_to_text` — MiniMax sync/SSE TTS & ASR ingress
  - `POST /v1/chat/completions` — Xiaomi MiMo audio (`audio.format` / `audio.voice` / `stream: true`) & `input_audio`
  - `GET /v1/models` — Aggregated catalog across providers and route groups (auth-protected)
  - `GET /v1/quota` — Current UTC month spend and channel usage (masked keys only)
  - `GET /healthz` — Liveness probe
- **Admin Console (`:8092`, LAN / Tailscale only)**
  - **Overview** (`?tab=overview`), **Providers** (`?tab=providers`), **Router** (`?tab=routing`), **Gateway** (`?tab=gateway`), **Logs** (`?tab=logs`)
  - Protected JSON & WS admin routes under `/api/admin/*` (HttpOnly session cookie auth)

---

## Configuration

<details>
<summary>Environment variables reference (expand)</summary>

| Env                     | Default                                     | Meaning                                                                |
| ----------------------- | ------------------------------------------- | ---------------------------------------------------------------------- |
| `LISTEN_ADDR`           | `0.0.0.0:8090`                              | Unified multi-protocol gateway listen address                          |
| `ADMIN_LISTEN_ADDR`     | `0.0.0.0:8092` (`disabled` to turn off)     | Dedicated admin dashboard & `/api/admin/*` listener                    |
| `ADMIN_PASSWORD`        | (falls back to `GATEWAY_API_KEY`)           | Passphrase for `:8092` HttpOnly cookie sign-in                         |
| `ADMIN_STATIC_DIR`      | `/usr/local/share/voice-gateway/web`        | Path to exported Next.js admin UI bundle                               |
| `GATEWAY_DB_PATH`       | `/data/gateway.db`                          | SQLite WAL database path (channels, usage, groups, aliases, logs)      |
| `GATEWAY_API_KEY`       | (unset = open)                              | Master inbound auth key on `:8091` (works alongside `sk-vg-...` tokens) |
| `GATEWAY_PUBLIC_URL`    | (unset)                                     | Optional public/tunnel base URL displayed in `:8092` **Gateway** view  |
| `ROUTING_ORDER`         | `gemini,minimax,openai,xiaomi_mimo`         | First-boot default protocol priority chain (hot-editable in `:8092`)   |
| `GEMINI_KEYS`           | (first-boot seed)                           | Comma-separated `name:limit_usd:api_key` Gemini pool                   |
| `GEMINI_API_BASE`       | `https://generativelanguage.googleapis.com` | Default Gemini API base URL                                            |
| `GEMINI_TTS_MODEL`      | `gemini-3.8-flash-tts`                      | Default Gemini TTS model                                               |
| `GEMINI_STT_MODEL`      | `gemini-3.8-flash`                          | Default Gemini STT model                                               |
| `GEMINI_TTS_VOICE`      | `Aoede`                                     | Default Gemini prebuilt voice                                          |
| `GEMINI_QUOTA_FILE`     | `/data/quota.json`                          | Legacy JSON ledger migrated once on first SQLite bootstrap             |
| `OPENAI_KEYS`           | (first-boot seed)                           | Comma-separated `name:limit_usd:api_key` OpenAI-compatible key pool    |
| `OPENAI_API_KEY`        | (fallback single key)                       | Optional single OpenAI key seeded when pool is empty                   |
| `OPENAI_API_BASE`       | `https://api.openai.com/v1`                 | Default OpenAI / compatible relay base URL                             |
| `OPENAI_TTS_MODEL`      | `(empty — retired)`                         | Optional custom TTS model for OpenAI-compatible relays only            |
| `OPENAI_STT_MODEL`      | `gpt-transcribe`                            | Default OpenAI STT model                                               |
| `OPENAI_TTS_VOICE`      | `coral`                                     | Default OpenAI voice                                                   |
| `MINIMAX_API_KEY`       | (first-boot seed)                           | MiniMax platform API key                                               |
| `MINIMAX_API_BASE`      | `https://api.minimaxi.com`                  | MiniMax API base URL                                                   |
| `MINIMAX_MODEL`         | `asr-1.0`                                   | Default MiniMax ASR model                                              |
| `MINIMAX_TTS_MODEL`     | `speech-2.8-turbo`                          | Default MiniMax TTS model                                              |
| `MINIMAX_VOICE`         | `female-shaonv`                             | Default MiniMax TTS voice                                              |
| `XIAOMI_MIMO_KEYS`      | (first-boot seed)                           | Comma-separated `name:limit_usd:api_key` Xiaomi MiMo channels          |
| `MIMO_API_KEY`          | (fallback single key)                       | Single Xiaomi MiMo key (`XIAOMI_MIMO_API_KEY` alias also accepted)     |
| `XIAOMI_MIMO_API_BASE`  | `https://api.xiaomimimo.com/v1`             | MiMo pay-as-you-go or Token Plan CN base URL                           |
| `XIAOMI_MIMO_TTS_MODEL` | `mimo-v2.5-tts`                             | Default Xiaomi MiMo TTS model                                          |
| `XIAOMI_MIMO_STT_MODEL` | `mimo-v2.6-pro`                             | Default Xiaomi MiMo STT audio model                                    |
| `XIAOMI_MIMO_TTS_VOICE` | `冰糖`                                      | Default Xiaomi MiMo voice (`冰糖`, `茉莉`, `苏打`, `白桦`, `Mia`, etc.) |

</details>

---

## Development

```bash
cargo test                                  # Rust unit, SQLite migration & failover integration tests
cargo clippy --all-targets -- -D warnings   # Lint Rust backend
cd web && pnpm typecheck && pnpm build      # Typecheck and export static Next.js admin UI
```

Requires `ffmpeg` on `PATH` for `opus` transcoding tests and runtime conversion when an upstream does not emit native Opus.

## License

[MIT](LICENSE)
