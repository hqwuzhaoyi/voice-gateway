<h1 align="center">
  <img src="../../docs/assets/logo.svg" alt="voice-gateway" width="48" valign="middle" /> voice-gateway
</h1>

<p align="center">
  <a href="https://github.com/hqwuzhaoyi/voice-gateway"><img src="https://img.shields.io/github/stars/hqwuzhaoyi/voice-gateway?style=flat&amp;label=%E2%98%85&amp;color=111113" alt="GitHub stars" /></a>
  <a href="https://github.com/hqwuzhaoyi/voice-gateway/actions/workflows/ci.yml"><img src="https://github.com/hqwuzhaoyi/voice-gateway/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MIT-111113?style=flat" alt="License: MIT" /></a>
  <img src="https://img.shields.io/badge/Rust%20%2B%20Next.js-v1.0.0-3f3f46?style=flat" alt="Stack: Rust + Next.js v1.0.0" />
  <a href="https://github.com/hqwuzhaoyi/voice-gateway/pkgs/container/voice-gateway"><img src="https://img.shields.io/badge/GHCR-voice--gateway-4493F8?style=flat" alt="Container Image on GHCR" /></a>
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> · <strong>简体中文</strong></sub>
</p>

<h2 align="center">一个语音网关，打通全部主流语音协议。</h2>

<p align="center">
  基于 Rust 与 Next.js 构建的开源多协议语音网关（<code>v1.0.0</code>），统一覆盖 TTS、STT 与 OpenAI Realtime WebSocket。客户端可用 OpenAI、Gemini、MiniMax 或小米 MiMo 任意协议接入，通过标准 IR 调度到多上游通道池，并内置额度熔断、自动容灾回退与 SQLite WAL 账本管理台。
</p>

<h3 align="center"><a href="#快速开始"><ins>快速开始</ins></a> &nbsp;·&nbsp; <a href="#核心特性"><ins>核心特性</ins></a> &nbsp;·&nbsp; <a href="#协议与架构"><ins>协议与架构</ins></a> &nbsp;·&nbsp; <a href="#配套客户端"><ins>配套客户端</ins></a> &nbsp;·&nbsp; <a href="#接口列表"><ins>接口列表</ins></a></h3>

<p align="center">
  <img src="../../docs/assets/hero-overview.png" alt="voice-gateway 总览控制台：月度消耗、14 天趋势图、通道健康条与最近调用流水" width="960" />
</p>

---

## 核心特性

<table>
<tr>
<td width="46%" valign="middle">

### 分供应商通道池与实时试听台

按 **Gemini**、**OpenAI**、**MiniMax**、**小米 MiMo** 分别追踪月度额度与消费，管理按优先级排序的 API Key 通道池，支持配置单通道 UTC 月度美元封顶（`0` = 包月 Token Plan 不封顶）。内置官方模型与音色目录，可直接在控制台中测试 **HTTP 语音合成**、**OpenAI Realtime WS (`/v1/realtime`)** 边收边播流式试听以及麦克风 / 文件 **STT 回环识别**。

</td>
<td width="54%">
  <img src="../../docs/assets/feature-providers.png" alt="供应商 Provider 视图：月度账本、API Key 通道池、模型音色目录以及 HTTP / Realtime WebSocket 实时试听台" width="100%" />
</td>
</tr>
<tr>
<td width="46%" valign="middle">

### 路由组、模型别名与自动回退

由内置 `default` 路由组统一维护全局协议优先级链与各协议默认 TTS/STT 模型及音色；支持创建自定义路由组（按顺序 `priority` 或剩余额度比例优先 `quota_first`，在 `/v1/models` 中以 `owned_by: "group"` 暴露，并可通过 `<slug>` 或 `group/<slug>` 调用），同时支持如 `tts-hd-cn` 的精确别名映射。SSE 流式语音（首包前缓冲）与 Realtime WebSocket（`101` 握手前建连）均支持遇 `429`、`5xx` 或额度耗尽时无感切换下一条可用通道。

</td>
<td width="54%">
  <img src="../../docs/assets/feature-router.png" alt="路由 Router 视图：默认路由组、quota_first 自定义路由组与模型别名映射" width="100%" />
</td>
</tr>
<tr>
<td width="46%" valign="middle">

### 多密钥网关与一键接入

为不同客户端签发、复制、轮换、启停或撤销独立的 `sk-vg-...` API 密钥，按天、按月与累计隔离统计请求数、Token 消耗与费用。集中切换 LAN、Local 与公网隧道域名入口，并提供可一键复制的 `curl` 与 Realtime WebSocket 接入片段。

</td>
<td width="54%">
  <img src="../../docs/assets/feature-gateway.png" alt="网关 Gateway 视图：可复制入口地址、多客户端 sk-vg 密钥与一键接入示例" width="100%" />
</td>
</tr>
<tr>
<td width="46%" valign="middle">

### 请求轨迹、深色模式与中英切换

按类型（`TTS` / `STT` / `101 WS` Realtime）、通道或状态筛选可检索的调用流水，点击任意记录即可查看完整的上游多跳尝试轨迹。侧边栏支持折叠为图标栏，搭配 `⌘K` 命令面板、浅色/深色主题切换与即时 `中文 / EN` 双语界面。

</td>
<td width="54%">
  <img src="../../docs/assets/feature-logs-dark.png" alt="深色模式下的调用流水 Logs 视图：展示 TTS、REALTIME 101 WS、STT 调用记录与改道状态" width="100%" />
</td>
</tr>
</table>

**同时内置：**

- **额度防超支护栏与耗尽熔断**：请求发起前预估费用并自动跳过逼近月度 USD 封顶的通道；上游返回 `402` 或计费耗尽错误时，自动将该通道标记为当月已耗尽并立即切换下一通道或备用协议。
- **跨协议音色与语气指令映射**：容灾切换时在 OpenAI（13 音色）、Gemini（30 官方预置音色）、MiniMax（`female-*` / `male-*`）与小米 MiMo（9 音色）之间自动映射或安全回退，并在 OpenAI 兼容中转、Gemini 与 MiMo 间透传或转换 `instructions` 风格指令。
- **自动本地音频转码**：入站统一标准化 `mp3`、`wav`、`flac`、`pcm`（`pcm16` / `linear16`）与 `opus`（`ogg` / `ogg_opus`），当上游无法原生输出目标编码时自动调用 `ffmpeg` 完成本地转码。
- **零外部依赖 SQLite WAL 与无损迁移**：内嵌 `rusqlite` 单文件 SQLite WAL 数据库持久化通道配置、月/日用量账本、路由组、模型别名、客户端密钥、请求流水与登录会话，并支持首次启动时从旧版 `quota.json` 单向无损迁移。
- **独立管理面安全隔离**：`:8092` 管理控制台与 `/api/admin/*` 运行在独立监听端口上，绝不挂载于 `:8091` 语音端口；支持常量时间密码校验、登录防爆破限流（60 秒最多 8 次失败）与 SHA-256 哈希存储的 7 天 `HttpOnly` 会话 Cookie。

---

## 协议与架构

<p align="center">
  <kbd>OpenAI Audio &amp; SSE</kbd> &nbsp;
  <kbd>OpenAI Realtime WS</kbd> &nbsp;
  <kbd>Google Gemini</kbd> &nbsp;
  <kbd>MiniMax t2a_v2 &amp; ASR</kbd> &nbsp;
  <kbd>小米 MiMo</kbd>
</p>

```text
OpenAI   (/v1/audio/*, /v1/models, /v1/realtime WS)  ┐                     ┌── Gemini      (AI Studio / 兼容地址 + :streamGenerateContent)
Gemini   (/v1beta/models/{m}:generateContent|stream) ├──▶ Canonical IR ──┼── MiniMax     (t2a_v2 同步 & hex SSE + speech_to_text)
MiniMax  (/v1/t2a_v2, /v1/speech_to_text)            │    (:8091 Bridge)   ├── OpenAI      (/v1/audio/transcriptions + /v1/realtime WS + 兼容中转站)
MiMo     (/v1/chat/completions audio 同步/SSE & STT) ┘         ▲           └── 小米 MiMo   (mimo-v2.5-tts SSE + mimo-v2.6-pro input_audio)
                                                               │
operator ── Localhost / LAN / Tailscale ───────────▶ Admin   (:8092) ──▶ SQLite WAL (channels, ledger, route_groups, model_aliases, gateway_tokens)
```

### 支持的协议与能力矩阵

| 供应商 / 协议方言       | 入站端点                                                                                          | 上游端点                                                  | 支持能力                           | 默认模型与音色                                                           |
| ----------------------- | ------------------------------------------------------------------------------------------------- | --------------------------------------------------------- | ---------------------------------- | ------------------------------------------------------------------------ |
| **OpenAI 及兼容中转**   | `/v1/audio/speech`、`/v1/audio/voices`、`/v1/audio/transcriptions`、`/v1/audio/translations`、`/v1/realtime`、`/v1/models` | `/v1/audio/transcriptions`、`/v1/realtime`（兼容中转支持 `/v1/audio/speech`） | STT、Realtime WS（+ 兼容中转 TTS） | `gpt-transcribe` / `gpt-realtime-2.1-mini` / `coral`（官方 TTS 已下线，兼容中转可选配） |
| **Google Gemini**       | `/v1beta/models/{model}:generateContent`、`:streamGenerateContent`                                | Gemini REST + SSE（`x-goog-api-key`）                     | TTS（同步 + SSE）、STT（inline 音频） | `gemini-3.8-flash-tts` / `gemini-3.8-flash` / `Aoede`                    |
| **MiniMax**             | `/v1/t2a_v2`、`/v1/speech_to_text`                                                                | `/v1/t2a_v2`（同步 + hex SSE）、`/v1/speech_to_text`      | TTS（同步 + SSE）、STT             | `speech-2.8-turbo` / `asr-1.0` / `female-shaonv`                         |
| **小米 MiMo**           | `/v1/chat/completions`（`audio` 与 `input_audio`）                                                | `/v1/chat/completions`（音频同步/SSE 与多模态 STT）       | TTS（同步 + SSE）、STT             | `mimo-v2.5-tts` / `mimo-v2.6-pro` / `冰糖`                               |

### 路由优先级规则

HTTP TTS 与 STT 请求（`CanonicalTtsRequest` / `CanonicalSttRequest`）按以下优先级解析候选协议链：

1. **精确模型别名**（`model_aliases`）——优先将自定义模型名（如 `tts-hd-cn`）精确映射到指定协议、上游模型与可选默认音色（开启回退时按 `routing_order` 兜底）。
2. **自定义路由组**（`route_groups`）——当 `model` 命中 `<slug>` 或 `group/<slug>` 时，按组内 `priority` 或 `quota_first`（剩余额度比例最高优先）策略与成员覆盖参数调度。
3. **显式协议前缀**：
   - `mimo-*` 或 `xiaomi/*` -> 小米 MiMo（自动剥离 `xiaomi/`）
   - `speech-*`、`asr-*` 或 `minimax*` -> MiniMax
   - `openai/*`、`gpt-transcribe*` 或 `gpt-4o*transcribe*` -> OpenAI 池（自动剥离 `openai/`；`openai/*` TTS 仅命中开启了 `tts` 能力的兼容中转站通道）
   - `gemini-*` -> 优先走 Gemini 池（开启回退时可跨协议兜底）
4. **默认路由链**——入站兼容占位符（`tts-1`、`tts-1-hd`、`gpt-4o-mini-tts` 含日期快照）、`whisper-1` 或省略 `model` 按 `default` 路由组顺序依次尝试（默认 `gemini -> minimax -> openai -> xiaomi_mimo`）。官方 OpenAI 通道默认仅启用 `stt` 能力（保留 `/v1/realtime` 实时语音），TTS 会自动调度至 Gemini / MiniMax / 小米 MiMo。响应头 `x-voice-provider` 返回实际命中的 `<protocol>:<channel>`，SSE 流式响应同时附带 `x-voice-model` 与 `x-voice-fallback`。

> **Realtime WebSocket（`GET /v1/realtime`）**：直接透传连接至处于活跃状态的 OpenAI 通道池（按优先级排序；当未指定 `model` 或 `intent` 如 `intent=transcription` 时默认 `model=gpt-realtime-2.1-mini`），若上游握手拒绝则在返回 `101 Switching Protocols` 前自动切换下一条 OpenAI 通道。

---

## 配套客户端

需要配合 `voice-gateway` 使用的原生桌面端与移动端语音输入客户端？欢迎查看开源配套项目 **[`hqwuzhaoyi/voice-input`](https://github.com/hqwuzhaoyi/voice-input)** —— 基于 Swift 6 与 SwiftUI 原生打造：

- **macOS 客户端（`VoiceInput`，macOS 14.0+）**：菜单栏常驻按键说话（Push-to-Talk）听写体验，搭配极简悬浮 HUD、媒体播放平滑淡出暂停/淡入恢复、AirPods 蓝牙 HFP/A2DP 护航以及基于 GitHub Releases 的应用内自动更新。
- **iOS 套件（`VoiceInputiOS`、`VoiceInputKeyboard`、`VoiceInputWidgets`，iOS 17.0+）**：iPhone 宿主应用、带 pre-edit 顶部草稿条与 TrackPoint 光标微调的自定义语音输入法键盘扩展，以及锁屏/灵动岛 Live Activity 小组件。
- **网关联动方式**：通过 `ws(s)://<gateway>/v1/realtime?intent=transcription` 实时推流 PCM16 音频进行流式转写（使用 OpenAI Realtime 转写协议及 `gpt-4o-transcribe`），同时支持 `POST /v1/audio/transcriptions` HTTP 批量识别以及 `GET /healthz` / `GET /v1/models` 连通性探测。可在 `:8092` **网关** 页为每台设备签发独立 `sk-vg-...` 密钥，实现用量隔离统计并自动继承服务端多通道 Realtime WebSocket 容灾能力。

---

## 快速开始

### Docker 镜像（GHCR）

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

启动后访问 `http://127.0.0.1:8092/` 即可在页面中录入上游 Key、配置路由组并签发客户端 `sk-vg-...` Token。

### Docker Compose

可直接使用公开 GHCR 镜像创建简洁的 `docker-compose.yml`（请勿将 `:8092` 暴露到公网）：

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

执行 `docker compose up -d` 即可启动。

### 双端口架构与安全隔离

- **语音网关（宿主机 `:8091` -> 容器 `:8090`）**：承载全部对外语音接口（`/v1/*`、`/v1beta/*`、`/v1/realtime`、`/healthz`）。在配置 `GATEWAY_API_KEY` 或签发 `sk-vg-...` 客户端密钥后，可置于 TLS 反向代理或隧道之后供客户端接入。
- **管理控制台（`:8092`）**：在完全独立的监听端口提供 Next.js 管理台与 `/api/admin/*` 接口。请仅绑定 `127.0.0.1`、可信局域网或 Tailscale 内网，切勿直接暴露到公网；无头部署场景可设置 `ADMIN_LISTEN_ADDR=disabled` 关闭管理面。

### 使用 `curl` 验活

```bash
# 存活检查
curl -fsS http://127.0.0.1:8091/healthz

# OpenAI 兼容同步 TTS 合成
curl -sS -X POST http://127.0.0.1:8091/v1/audio/speech \
  -H "Authorization: Bearer $GATEWAY_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model":"tts-1","voice":"coral","input":"你好，voice-gateway","response_format":"mp3"}' \
  --output speech.mp3

# OpenAI 兼容 SSE 流式 TTS
curl -N -sS -X POST http://127.0.0.1:8091/v1/audio/speech \
  -H "Authorization: Bearer $GATEWAY_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model":"tts-1","voice":"coral","input":"流式语音合成测试","response_format":"mp3","stream_format":"sse"}'

# OpenAI 兼容 STT 转写
curl -sS -X POST http://127.0.0.1:8091/v1/audio/transcriptions \
  -H "Authorization: Bearer $GATEWAY_API_KEY" \
  -F "file=@speech.mp3" \
  -F "model=whisper-1"
```

`:8091` 入站鉴权同时支持 `Authorization: Bearer <key>`、`x-goog-api-key: <key>`、`api-key: <key>`、`?key=<key>` 以及 WebSocket 子协议 `Sec-WebSocket-Protocol: openai-insecure-api-key.<key>`。

---

## 接口列表

- **语音网关（宿主机 `:8091` / 容器 `:8090`）**
  - `GET /` — 服务基本信息与支持的协议/路由顺序
  - `POST /v1/audio/speech` — OpenAI 同步（`mp3` / `wav` / `flac` / `pcm` / `pcm16` / `opus`）与 SSE 流式（`stream_format: "sse"`）
  - `GET /v1/audio/voices`、`GET /v1/audio/speech/voices` — 音色发现端点（返回 `{"voices": [...]}`），按活跃 TTS 路由顺序汇总可用音色，支持可选 `?provider=` / `?model=` 筛选（需鉴权）
  - `POST /v1/audio/transcriptions`、`POST /v1/audio/translations` — OpenAI 语音识别与翻译（`json`、`verbose_json`）
  - `GET /v1/realtime` — OpenAI Realtime WebSocket 代理（支持 `?model=...` 或 `?intent=transcription`，以及 `101` 握手前多通道容灾切换与日志追踪）
  - `POST /v1beta/models/{model}:generateContent` & `:streamGenerateContent` — Gemini 原生入站
  - `POST /v1/t2a_v2`、`POST /v1/speech_to_text` — MiniMax 原生入站
  - `POST /v1/chat/completions` — 小米 MiMo 音频输出与 `input_audio` 转写
  - `GET /v1/models` — 全协议、模型别名与路由组可用模型清单（需鉴权）
  - `GET /v1/quota` — 当月 UTC 额度消耗汇总（Key 严格脱敏，需鉴权）
  - `GET /healthz` — 存活探针
- **管理控制台（`:8092`，仅限本机 / 局域网 / Tailscale 内网访问）**
  - 5 个主视图：**总览** (`?tab=overview`)、**供应商 Provider** (`?tab=providers`)、**路由 Router** (`?tab=routing`)、**网关** (`?tab=gateway`)、**调用流水** (`?tab=logs`)
  - 全部管理接口位于 `/api/admin/*`（HttpOnly 会话 Cookie 认证）及 `GET /healthz`

---

## 环境变量配置

<details>
<summary>展开查看完整环境变量说明</summary>

| 环境变量                | 默认值                                      | 说明                                                               |
| ----------------------- | ------------------------------------------- | ------------------------------------------------------------------ |
| `LISTEN_ADDR`           | `0.0.0.0:8090`                              | 多协议网关监听地址                                                 |
| `ADMIN_LISTEN_ADDR`     | `0.0.0.0:8092`（设为 `disabled` / `none` 关闭） | 独立管理台与 `/api/admin/*` 监听地址                           |
| `ADMIN_PASSWORD`        | （未设时回退至 `GATEWAY_API_KEY`）          | `:8092` 管理台登录密码                                             |
| `ADMIN_STATIC_DIR`      | `/usr/local/share/voice-gateway/web`        | 导出的 Next.js 管理台静态文件目录                                  |
| `GATEWAY_DB_PATH`       | `/data/gateway.db`                          | SQLite WAL 数据库路径                                              |
| `GATEWAY_API_KEY`       | （未设且无 `sk-vg-` 密钥时不鉴权）          | `:8091` 主鉴权密钥（可与 `sk-vg-...` 客户端密钥共存）              |
| `GATEWAY_PUBLIC_URL`    | （空）                                      | 可选公网/隧道地址，展示于 `:8092`「网关」页                        |
| `ROUTING_ORDER`         | `gemini,minimax,openai,xiaomi_mimo`         | 首次初始化的默认协议链顺序（之后可在 `:8092` 热修改）              |
| `RUST_LOG`              | `info`                                      | `tracing_subscriber` 日志过滤级别（如 `info`、`debug`）            |
| `GEMINI_KEYS`           | （首次初始化导入）                          | 逗号分隔 `name:limit_usd:api_key` Gemini 通道池                    |
| `GEMINI_API_BASE`       | `https://generativelanguage.googleapis.com` | Gemini 默认 API Base                                               |
| `GEMINI_TTS_MODEL`      | `gemini-3.8-flash-tts`                      | Gemini 默认 TTS 模型                                               |
| `GEMINI_STT_MODEL`      | `gemini-3.8-flash`                          | Gemini 默认 STT 模型                                               |
| `GEMINI_TTS_VOICE`      | `Aoede`                                     | Gemini 默认音色                                                    |
| `GEMINI_QUOTA_FILE`     | （可选，如 `/data/quota.json`）             | 旧版 JSON 账本路径（首次迁移时单向无损导入）                       |
| `OPENAI_KEYS`           | （首次初始化导入）                          | 逗号分隔 `name:limit_usd:api_key` OpenAI / 兼容中转池              |
| `OPENAI_API_KEY`        | （单 Key 兜底）                             | `OPENAI_KEYS` 为空时的单 Key 种子（默认月度封顶 `$20`）            |
| `OPENAI_API_BASE`       | `https://api.openai.com/v1`                 | OpenAI / 兼容中转默认 Base URL                                     |
| `OPENAI_TTS_MODEL`      | `（空，已下线）`                            | 可选；仅第三方 OpenAI 兼容中转站需配置自定义 TTS 模型              |
| `OPENAI_STT_MODEL`      | `gpt-transcribe`                            | OpenAI 默认 STT 模型                                               |
| `OPENAI_TTS_VOICE`      | `coral`                                     | OpenAI 默认音色                                                    |
| `MINIMAX_API_KEY`       | （首次初始化导入）                          | MiniMax 平台 API Key                                               |
| `MINIMAX_API_BASE`      | `https://api.minimaxi.com`                  | MiniMax API Base URL                                               |
| `MINIMAX_MODEL`         | `asr-1.0`                                   | MiniMax 默认 ASR 模型                                              |
| `MINIMAX_TTS_MODEL`     | `speech-2.8-turbo`                          | MiniMax 默认 TTS 模型                                              |
| `MINIMAX_VOICE`         | `female-shaonv`                             | MiniMax 默认音色                                                   |
| `XIAOMI_MIMO_KEYS`      | （首次初始化导入）                          | 逗号分隔 `name:limit_usd:api_key` 小米 MiMo 通道                   |
| `MIMO_API_KEY`          | （单 Key 兜底）                             | 小米 MiMo 单 Key（兼容 `XIAOMI_MIMO_API_KEY`，默认不封顶 `$0`）    |
| `XIAOMI_MIMO_API_BASE`  | `https://api.xiaomimimo.com/v1`             | 小米 MiMo 按量或 Token Plan CN 地址                                |
| `XIAOMI_MIMO_TTS_MODEL` | `mimo-v2.5-tts`                             | 小米 MiMo 默认 TTS 模型                                            |
| `XIAOMI_MIMO_STT_MODEL` | `mimo-v2.6-pro`                             | 小米 MiMo 默认 STT 模型                                            |
| `XIAOMI_MIMO_TTS_VOICE` | `冰糖`                                      | 小米 MiMo 默认音色（`冰糖`、`茉莉`、`苏打`、`白桦`、`Mia` 等）     |

</details>

---

## 本地开发与参与贡献

```bash
cargo test                                              # 运行 59 项 Rust 单元、SQLite 迁移、Realtime WS 与容灾测试
cargo clippy --all-targets -- -D warnings               # 零告警检查 Rust 后端代码规范
cd web && pnpm install --frozen-lockfile && pnpm typecheck && pnpm build
```

当上游不原生输出目标格式（如 `opus`）时，网关会在运行时通过 `ffmpeg` 进行转码；运行相关单测与本地构建也请确保 `PATH` 中已安装 `ffmpeg`。

欢迎提交 Issue、Bug 反馈、新上游协议适配器与 Pull Request。GitHub Actions CI 会在每次 Pull Request 上自动校验 `cargo test`、`cargo clippy --all-targets -- -D warnings`、Next.js 静态导出（`pnpm --dir web build`）与 Docker Buildx 构建。

## 许可证

`voice-gateway` 基于 [MIT License](../../LICENSE) 开源。
