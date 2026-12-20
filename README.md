<h1 align="center">
  <img src="docs/assets/logo.svg" alt="voice-gateway" width="48" valign="middle" /> voice-gateway
</h1>

<p align="center">
  <a href="https://github.com/hqwuzhaoyi/voice-gateway"><img src="https://img.shields.io/github/stars/hqwuzhaoyi/voice-gateway?style=flat&amp;label=%E2%98%85&amp;color=111113" alt="GitHub stars" /></a>
  <a href="https://github.com/hqwuzhaoyi/voice-gateway/actions/workflows/ci.yml"><img src="https://github.com/hqwuzhaoyi/voice-gateway/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-111113?style=flat" alt="License: MIT" /></a>
  <img src="https://img.shields.io/badge/Rust%20%2B%20Next.js-v1.0.0-3f3f46?style=flat" alt="Stack: Rust + Next.js v1.0.0" />
  <a href="https://github.com/hqwuzhaoyi/voice-gateway/pkgs/container/voice-gateway"><img src="https://img.shields.io/badge/GHCR-voice--gateway-4493F8?style=flat" alt="Container Image on GHCR" /></a>
</p>

<p align="center">
  <sub><strong>English</strong> · <a href="docs/readme/README.zh-CN.md">简体中文</a></sub>
</p>

<h2 align="center">One speech gateway for every voice protocol.</h2>

<p align="center">
  Open-source multi-protocol TTS, STT, and OpenAI Realtime WebSocket gateway (<code>v1.0.0</code>) built in Rust with a Next.js admin console. Accept OpenAI, Gemini, MiniMax, or Xiaomi MiMo requests and route across upstream pools with quota guardrails, automatic failover, and SQLite WAL ledgers.
</p>

<h3 align="center"><a href="#quick-start"><ins>Quick Start</ins></a> &nbsp;·&nbsp; <a href="#features"><ins>Features</ins></a> &nbsp;·&nbsp; <a href="#protocols--architecture"><ins>Protocols</ins></a> &nbsp;·&nbsp; <a href="#companion-client"><ins>Companion Client</ins></a> &nbsp;·&nbsp; <a href="#endpoints"><ins>Endpoints</ins></a></h3>

<p align="center">
  <img src="docs/assets/hero-overview.png" alt="voice-gateway Overview console showing monthly spend, 14-day trend chart, channel health strip, and recent requests" width="960" />
</p>

---

## Features

<table>
<tr>
<td width="46%" valign="middle">

### Per-Provider Pools & Live Sandbox

Track monthly spend across Gemini, OpenAI, MiniMax, and Xiaomi MiMo, manage priority-ordered API key pools with optional UTC monthly USD caps (`0` = uncapped for token plans), browse official model & voice catalogs, and test **HTTP Speech**, **OpenAI Realtime WS (`/v1/realtime`)** live PCM16 streaming, and mic/file **STT** roundtrips directly inside the admin console.

</td>
<td width="54%">
  <img src="docs/assets/feature-providers.png" alt="Providers view with OpenAI pool monthly ledger, channel pool, models & voices catalog, and HTTP/Realtime WebSocket sandbox" width="100%" />
</td>
</tr>
<tr>
<td width="46%" valign="middle">

### Route Groups, Aliases & Failover

Maintain global protocol order and default TTS/STT models and voices inside the built-in `default` route group, create custom groups with `priority` or `quota_first` strategies (listed in `/v1/models` with `owned_by: "group"` and addressable via `<slug>` or `group/<slug>`), and map exact aliases like `tts-hd-cn`. Both SSE audio streams (pre-first-chunk buffered) and Realtime WebSocket upgrades (`pre-101`) fail over transparently on `429`, `5xx`, or quota depletion.

</td>
<td width="54%">
  <img src="docs/assets/feature-router.png" alt="Router view showing Default Route Group, custom quota_first CN Low-Latency group, and Model Aliases" width="100%" />
</td>
</tr>
<tr>
<td width="46%" valign="middle">

### Multi-Token Gateway & Quick Onboarding

Issue, copy, rotate, enable/disable, or revoke per-client `sk-vg-...` API keys with isolated daily, monthly, and total request, token, and cost attribution. Switch between LAN, local, and public tunnel URLs and copy ready-to-run `curl` or Realtime WebSocket snippets with one click.

</td>
<td width="54%">
  <img src="docs/assets/feature-gateway.png" alt="Gateway view displaying copyable OpenAI/Gemini/MiniMax/Realtime URLs, client sk-vg tokens, and Quick Connect snippets" width="100%" />
</td>
</tr>
<tr>
<td width="46%" valign="middle">

### Request Traces, Dark Mode & Bilingual UI

Filter searchable TTS, STT, and `101 WS` Realtime request logs by protocol, channel, or status, and open any row to inspect the multi-hop upstream attempt trace. Built with a collapsible sidebar, `⌘K` command palette, light/dark themes, and instant `EN / 中文` UI switching.

</td>
<td width="54%">
  <img src="docs/assets/feature-logs-dark.png" alt="Logs view in dark mode displaying TTS, REALTIME 101 WS, and STT request records with Fallback and status badges" width="100%" />
</td>
</tr>
</table>

**Also in the box:**

- **Quota Guardrails & Exhaustion Circuit-Breaker**: Pre-flight cost estimation skips channels approaching their monthly USD cap; `402` or billing exhaustion responses automatically mark a channel exhausted for the UTC month and advance to the next channel or fallback protocol.
- **Cross-Protocol Voice & Style Normalization**: Maps or safely falls back across OpenAI (13 voices), Gemini (30 prebuilt voices), MiniMax (`female-*` / `male-*`), and Xiaomi MiMo (9 voices) during failover, and forwards `instructions` across OpenAI-compatible relays, Gemini, and MiMo.
- **Automatic Local Audio Transcoding**: Normalizes `mp3`, `wav`, `flac`, `pcm` (`pcm16` / `linear16`), and `opus` (`ogg` / `ogg_opus`), invoking `ffmpeg` automatically whenever an upstream cannot emit the requested codec natively.
- **Zero-Dependency SQLite WAL & Legacy Migration**: Single-file SQLite WAL database (`rusqlite` bundled) persists channels, monthly/daily ledgers, route groups, aliases, client tokens, request logs, and admin sessions, with one-time lossless migration from legacy `quota.json`.
- **Dedicated Admin Security Isolation**: `:8092` Admin Console & `/api/admin/*` run on a separate listener never mounted on `:8091`, protected by constant-time passphrase checks, brute-force rate limiting (8 failed attempts / 60s), and SHA-256-hashed 7-day `HttpOnly` session cookies.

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
OpenAI   (/v1/audio/*, /v1/models, /v1/realtime WS)  ┐                     ┌── Gemini      (AI Studio / compatible + :streamGenerateContent)
Gemini   (/v1beta/models/{m}:generateContent|stream) ├──▶ Canonical IR ──┼── MiniMax     (t2a_v2 sync & hex SSE + speech_to_text)
MiniMax  (/v1/t2a_v2, /v1/speech_to_text)            │    (:8091 Bridge)   ├── OpenAI      (/v1/audio/transcriptions + /v1/realtime WS + compat relays)
MiMo     (/v1/chat/completions audio sync/SSE & STT) ┘         ▲           └── Xiaomi MiMo (mimo-v2.5-tts SSE + mimo-v2.6-pro input_audio)
                                                               │
operator ── Localhost / LAN / Tailscale ───────────▶ Admin   (:8092) ──▶ SQLite WAL (channels, ledger, route_groups, model_aliases, gateway_tokens)
```

### Supported Protocols & Capabilities

| Provider / Dialect   | Inbound Endpoints                                                             | Upstream Endpoints                                        | Capabilities                    | Default Models & Voice                                                   |
| -------------------- | ----------------------------------------------------------------------------- | --------------------------------------------------------- | ------------------------------- | ------------------------------------------------------------------------ |
| **OpenAI & Relays**  | `/v1/audio/speech`, `/v1/audio/voices`, `/v1/audio/transcriptions`, `/v1/audio/translations`, `/v1/realtime`, `/v1/models` | `/v1/audio/transcriptions`, `/v1/realtime` (+ `/v1/audio/speech` on compatible relays) | STT, Realtime WS (+ Relay TTS) | `gpt-transcribe` / `gpt-realtime-2.1-mini` / `coral` (TTS retired; optional relay model) |
| **Google Gemini**    | `/v1beta/models/{model}:generateContent`, `:streamGenerateContent`            | Gemini REST + SSE (`x-goog-api-key`)                      | TTS (Sync + SSE), STT (inline)  | `gemini-3.8-flash-tts` / `gemini-3.8-flash` / `Aoede`                    |
| **MiniMax**          | `/v1/t2a_v2`, `/v1/speech_to_text`                                            | `/v1/t2a_v2` (sync + hex SSE), `/v1/speech_to_text`       | TTS (Sync + SSE), STT           | `speech-2.8-turbo` / `asr-1.0` / `female-shaonv`                         |
| **Xiaomi MiMo**      | `/v1/chat/completions` (`audio` & `input_audio`)                              | `/v1/chat/completions` (audio sync/SSE & multimodal STT)  | TTS (Sync + SSE), STT           | `mimo-v2.5-tts` / `mimo-v2.6-pro` / `冰糖`                               |

### Routing Precedence

HTTP TTS & STT requests (`CanonicalTtsRequest` / `CanonicalSttRequest`) resolve their candidate chain in the following order:

1. **Exact Model Alias** (`model_aliases`) — resolves custom client names (e.g. `tts-hd-cn`) to a target protocol, upstream model, and optional default voice before any other rule (falling back across `routing_order` when fallback is enabled).
2. **Route Groups** (`route_groups`) — matches `<slug>` or `group/<slug>` and dispatches using the group's `priority` or `quota_first` (highest remaining quota ratio first) strategy with per-member model, voice, and instruction overrides.
3. **Explicit Provider Prefixes**:
   - `mimo-*` or `xiaomi/*` -> Xiaomi MiMo (`xiaomi/` stripped)
   - `speech-*`, `asr-*`, or `minimax*` -> MiniMax
   - `openai/*`, `gpt-transcribe*`, or `gpt-4o*transcribe*` -> OpenAI pool (`openai/` stripped; `openai/*` TTS only targets channels with `tts` capability enabled for compatible relays)
   - `gemini-*` -> prioritizes Gemini pool with optional cross-protocol fallback
4. **Default Chain** — inbound OpenAI TTS compatibility placeholders (`tts-1`, `tts-1-hd`, `gpt-4o-mini-tts` including dated snapshots), `whisper-1`, or omitted `model` follow the `default` route group order (`gemini -> minimax -> openai -> xiaomi_mimo` by default). Official OpenAI channels default to `stt` capability only (while keeping `/v1/realtime` active), so TTS routes to Gemini / MiniMax / Xiaomi MiMo automatically. Responses return `x-voice-provider` (`<protocol>:<channel>`), and SSE streams also include `x-voice-model` and `x-voice-fallback`.

> **Realtime WebSocket (`GET /v1/realtime`)**: Bypasses HTTP protocol translation and connects directly across active `openai` pool channels in priority order (defaulting to `model=gpt-realtime-2.1-mini` when neither `model` nor `intent` such as `intent=transcription` is supplied), failing over across channels before sending `101 Switching Protocols` if an upstream rejects the handshake.

**Voxt voice channels** use the same pre-upgrade failover within each provider pool. Supply a gateway credential to the client. The gateway replaces it with the channel key upstream.

- Gemini Live uses `GET /ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent` and the existing Gemini pool. The client selects the model in its setup frame.
- Bailian uses `GET /api-ws/v1/realtime?model=qwen3-asr-flash-realtime`. The model defaults to this value when omitted. Create a channel through authenticated `POST /api/admin/channels` with `{"name":"bailian","protocol":"dashscope","api_key":"<channel-key>","enabled":true}`. Optional `api_base` defaults to `https://dashscope.aliyuncs.com`. Manage these realtime-only channels via the admin API. HTTP routing groups and the console's HTTP probe exclude them.
- To retain client model names on a compatible OpenAI channel, set its `extra_json` string to `{"passthrough_models":true}`. This leaves provider selection unchanged.


---

## Companion Client

Looking for a native desktop or mobile dictation client backed by `voice-gateway`? Check out **[`hqwuzhaoyi/voice-input`](https://github.com/hqwuzhaoyi/voice-input)** — an open-source Swift 6 / SwiftUI Apple client built specifically to pair with this gateway:

- **macOS (`VoiceInput`, macOS 14.0+)**: Menu bar push-to-talk dictation with a minimalist floating HUD, smooth media auto-pause and fade-in recovery, AirPods Bluetooth HFP/A2DP protection, and built-in GitHub Releases auto-updates.
- **iOS (`VoiceInputiOS`, `VoiceInputKeyboard`, `VoiceInputWidgets`, iOS 17.0+)**: Native iPhone app, custom voice keyboard extension with a pre-edit draft bar and TrackPoint cursor control, plus Live Activity & Lock Screen widgets.
- **Gateway Integration**: Streams live PCM16 audio over `ws(s)://<gateway>/v1/realtime?intent=transcription` (using `gpt-4o-transcribe` over OpenAI Realtime transcription), supports HTTP transcription via `POST /v1/audio/transcriptions`, and probes connectivity via `GET /healthz` and `GET /v1/models`. Issue a dedicated per-device `sk-vg-...` key in `:8092` **Gateway** to isolate dictation usage and inherit multi-channel Realtime WebSocket failover automatically.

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

Create a minimal `docker-compose.yml` using the published GHCR image (avoid exposing `:8092` publicly):

```yaml
services:
  voice-gateway:
    image: ghcr.io/hqwuzhaoyi/voice-gateway:main
    restart: unless-stopped
    ports:
      - "8091:8090"
      - "127.0.0.1:8092:8092"
    environment:
      GATEWAY_API_KEY: "replace-with-master-key"
      ADMIN_PASSWORD: "replace-with-admin-pass"
    volumes:
      - voice-gateway-data:/data
    healthcheck:
      test: ["CMD", "bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/8090 && printf 'GET /healthz HTTP/1.0\\r\\n\\r\\n' >&3 && grep -q ok <&3"]
      interval: 30s
      timeout: 5s
      retries: 3
      start_period: 10s

volumes:
  voice-gateway-data:
```

Start with `docker compose up -d`.

### Dual-Port Architecture & Security

- **Gateway (`:8091` host -> `:8090` container)**: Serves all voice APIs (`/v1/*`, `/v1beta/*`, `/v1/realtime`, `/healthz`). Safe to expose behind TLS / reverse proxy when `GATEWAY_API_KEY` or `sk-vg-...` client tokens are configured.
- **Admin Console (`:8092`)**: Serves the Next.js console and `/api/admin/*` on a completely separate listener. Keep it bound to `127.0.0.1`, a trusted LAN, or Tailscale — never expose `:8092` directly to the public internet. Set `ADMIN_LISTEN_ADDR=disabled` to turn off the admin server in headless deployments.

### Verify with `curl`

```bash
# Liveness check
curl -fsS http://127.0.0.1:8091/healthz

# OpenAI-compatible sync TTS
curl -sS -X POST http://127.0.0.1:8091/v1/audio/speech \
  -H "Authorization: Bearer $GATEWAY_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model":"tts-1","voice":"coral","input":"Hello from voice-gateway","response_format":"mp3"}' \
  --output speech.mp3

# OpenAI-compatible SSE streaming TTS
curl -N -sS -X POST http://127.0.0.1:8091/v1/audio/speech \
  -H "Authorization: Bearer $GATEWAY_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model":"tts-1","voice":"coral","input":"Streaming audio check","response_format":"mp3","stream_format":"sse"}'

# OpenAI-compatible STT
curl -sS -X POST http://127.0.0.1:8091/v1/audio/transcriptions \
  -H "Authorization: Bearer $GATEWAY_API_KEY" \
  -F "file=@speech.mp3" \
  -F "model=whisper-1"
```

Inbound auth on `:8091` accepts `Authorization: Bearer <key>`, `x-goog-api-key: <key>`, `api-key: <key>`, `?key=<key>`, or WebSocket `Sec-WebSocket-Protocol: openai-insecure-api-key.<key>`.

---

## Endpoints

- **Gateway (`:8091` host / `:8090` container)**
  - `GET /` — Public service info & capability descriptor (version, protocols, `routing_order`)
  - `POST /v1/audio/speech` — OpenAI sync (`mp3`, `wav`, `flac`, `pcm`/`pcm16`, `opus`) & SSE (`stream_format: "sse"`)
  - `GET /v1/audio/voices`, `GET /v1/audio/speech/voices` — Discover available TTS voices (`{"voices": [...]}`) ordered by active TTS routing, with optional `?provider=` / `?model=` filters (auth-protected)
  - `POST /v1/audio/transcriptions`, `POST /v1/audio/translations` — OpenAI STT (`json`, `verbose_json`)
  - `GET /v1/realtime` — OpenAI Realtime WebSocket proxy (`?model=...` or `?intent=transcription`) with pre-upgrade channel failover & `101` tracing
  - `POST /v1beta/models/{model}:generateContent` & `:streamGenerateContent` — Gemini TTS/STT ingress
  - `POST /v1/t2a_v2`, `POST /v1/speech_to_text` — MiniMax sync/SSE TTS & ASR ingress
  - `POST /v1/chat/completions` — Xiaomi MiMo audio (`audio.format` / `audio.voice` / `stream: true`) & `input_audio`
  - `GET /v1/models` — Aggregated catalog across providers, aliases, and route groups (auth-protected)
  - `GET /v1/quota` — Current UTC month spend and channel usage (masked keys only, auth-protected)
  - `GET /healthz` — Liveness probe
- **Admin Console (`:8092`, localhost / LAN / Tailscale only)**
  - **Overview** (`?tab=overview`), **Providers** (`?tab=providers`), **Router** (`?tab=routing`), **Gateway** (`?tab=gateway`), **Logs** (`?tab=logs`)
  - Protected JSON & WS admin routes under `/api/admin/*` (HttpOnly session cookie auth) and `GET /healthz`

---

## Configuration

<details>
<summary>Environment variables reference (expand)</summary>

| Env                     | Default                                     | Meaning                                                                |
| ----------------------- | ------------------------------------------- | ---------------------------------------------------------------------- |
| `LISTEN_ADDR`           | `0.0.0.0:8090`                              | Unified multi-protocol gateway listen address                          |
| `ADMIN_LISTEN_ADDR`     | `0.0.0.0:8092` (`disabled` / `none` = off)  | Dedicated admin dashboard & `/api/admin/*` listener                    |
| `ADMIN_PASSWORD`        | (falls back to `GATEWAY_API_KEY`)           | Passphrase for `:8092` HttpOnly cookie sign-in                         |
| `ADMIN_STATIC_DIR`      | `/usr/local/share/voice-gateway/web`        | Path to exported Next.js admin UI bundle                               |
| `GATEWAY_DB_PATH`       | `/data/gateway.db`                          | SQLite WAL database path (channels, usage, groups, aliases, logs)      |
| `GATEWAY_API_KEY`       | (unset = open unless `sk-vg-` tokens exist) | Master inbound auth key on `:8091` (works alongside `sk-vg-...` tokens) |
| `GATEWAY_PUBLIC_URL`    | (unset)                                     | Optional public/tunnel base URL displayed in `:8092` **Gateway** view  |
| `ROUTING_ORDER`         | `gemini,minimax,openai,xiaomi_mimo`         | First-boot default protocol priority chain (hot-editable in `:8092`)   |
| `RUST_LOG`              | `info`                                      | `tracing_subscriber` log filter (e.g. `info`, `debug`)                 |
| `GEMINI_KEYS`           | (first-boot seed)                           | Comma-separated `name:limit_usd:api_key` Gemini pool                   |
| `GEMINI_API_BASE`       | `https://generativelanguage.googleapis.com` | Default Gemini API base URL                                            |
| `GEMINI_TTS_MODEL`      | `gemini-3.8-flash-tts`                      | Default Gemini TTS model                                               |
| `GEMINI_STT_MODEL`      | `gemini-3.8-flash`                          | Default Gemini STT model                                               |
| `GEMINI_TTS_VOICE`      | `Aoede`                                     | Default Gemini prebuilt voice                                          |
| `GEMINI_QUOTA_FILE`     | (optional, e.g. `/data/quota.json`)         | Legacy JSON ledger migrated once on first SQLite bootstrap             |
| `OPENAI_KEYS`           | (first-boot seed)                           | Comma-separated `name:limit_usd:api_key` OpenAI-compatible key pool    |
| `OPENAI_API_KEY`        | (fallback single key)                       | Optional single OpenAI key seeded with `$20` monthly cap when pool empty |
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
| `MIMO_API_KEY`          | (fallback single key)                       | Single Xiaomi MiMo key (`XIAOMI_MIMO_API_KEY` alias, uncapped `$0`)    |
| `XIAOMI_MIMO_API_BASE`  | `https://api.xiaomimimo.com/v1`             | MiMo pay-as-you-go or Token Plan CN base URL                           |
| `XIAOMI_MIMO_TTS_MODEL` | `mimo-v2.5-tts`                             | Default Xiaomi MiMo TTS model                                          |
| `XIAOMI_MIMO_STT_MODEL` | `mimo-v2.6-pro`                             | Default Xiaomi MiMo STT audio model                                    |
| `XIAOMI_MIMO_TTS_VOICE` | `冰糖`                                      | Default Xiaomi MiMo voice (`冰糖`, `茉莉`, `苏打`, `白桦`, `Mia`, etc.) |

</details>

---

## Development & Contributing

```bash
cargo test                                              # 59 Rust unit, SQLite migration, Realtime WS & failover tests
cargo clippy --all-targets -- -D warnings               # Lint Rust backend with warnings denied
cd web && pnpm install --frozen-lockfile && pnpm typecheck && pnpm build
```

Requires `ffmpeg` on `PATH` for `opus` transcoding tests and runtime conversion when an upstream does not emit the target format natively.

Issues, bug reports, new upstream provider adapters, and pull requests are welcome. GitHub Actions CI automatically runs `cargo test`, `cargo clippy --all-targets -- -D warnings`, static Next.js admin export (`pnpm --dir web build`), and Docker Buildx verification on every pull request.

## License

`voice-gateway` is open source under the [MIT License](LICENSE).
