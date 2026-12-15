<h1 align="center">
  <img src="../../docs/assets/logo.svg" alt="voice-gateway" width="44" valign="middle" /> voice-gateway
</h1>

<p align="center">
  <a href="https://github.com/hqwuzhaoyi/voice-gateway"><img src="https://img.shields.io/github/stars/hqwuzhaoyi/voice-gateway?style=flat&amp;label=%E2%98%85&amp;color=111113" alt="GitHub stars" /></a>
  <a href="https://github.com/hqwuzhaoyi/voice-gateway/actions/workflows/ci.yml"><img src="https://github.com/hqwuzhaoyi/voice-gateway/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <img src="https://img.shields.io/badge/license-MIT-111113?style=flat" alt="License: MIT" />
  <img src="https://img.shields.io/badge/Rust%20%2B%20Next.js-v1.0.0-3f3f46?style=flat" alt="Stack: Rust + Next.js v1.0.0" />
  <a href="https://github.com/hqwuzhaoyi/voice-gateway/pkgs/container/voice-gateway"><img src="https://img.shields.io/badge/GHCR-voice--gateway-4493F8?style=flat" alt="Container Image on GHCR" /></a>
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> · <strong>简体中文</strong></sub>
</p>

<h2 align="center">一个语音网关，打通全部主流语音协议。</h2>

<p align="center">
  基于 Rust 与 Next.js 构建的通用多协议语音网关（`v1.0.0`），同时覆盖 TTS、STT 与 OpenAI Realtime WebSocket。客户端可用 OpenAI、Gemini、MiniMax 或小米 MiMo 任意方言接入，统一经由标准 IR 调度到多上游通道，并内置额度账本、无损迁移、自动容灾回退与独立管理控制台。
</p>

<h3 align="center"><a href="#快速开始"><ins>快速开始</ins></a> &nbsp;·&nbsp; <a href="#核心特性"><ins>核心特性</ins></a> &nbsp;·&nbsp; <a href="#协议与架构"><ins>协议与架构</ins></a> &nbsp;·&nbsp; <a href="#接口列表"><ins>接口列表</ins></a></h3>

<p align="center">
  <img src="../../docs/assets/hero-overview.png" alt="voice-gateway 总览控制台：月度消耗、14 天趋势图、通道健康条与最近调用流水" width="960" />
</p>

---

## 核心特性

<table>
<tr>
<td width="46%" valign="middle">

### 分供应商通道池与实时试听台

按 **Gemini**、**OpenAI**、**MiniMax**、**小米 MiMo** 各自统计月度额度与消费，支持拖拽排序优先级及设置单通道月度封顶（`0` = 包月 Token Plan 不封顶）。内置官方模型与音色目录，可直接在控制台中测试 **HTTP 语音合成**、**OpenAI Realtime WS (`/v1/realtime`)** 边收边播流式试听以及麦克风 / 上传音频 **STT 回环识别**。

</td>
<td width="54%">
  <img src="../../docs/assets/feature-providers.png" alt="供应商 Provider 视图：月度账本、API Key 通道池、模型音色目录以及 HTTP / Realtime WebSocket 实时试听台" width="100%" />
</td>
</tr>
<tr>
<td width="46%" valign="middle">

### 路由组、模型别名与自动回退

由内置 `default` 路由组统一维护全局协议优先级链与各协议默认 TTS/STT 模型及音色，同时支持新建自定义路由组（按顺序 `priority` 或剩余额度优先 `quota_first`，在 `/v1/models` 中以 `group/<slug>` 暴露）。支持精确模型别名映射；SSE 流式在吐出首包音频前缓冲建连，遇到 `429` 或 `5xx` 自动无感切换下一条可用通道。

</td>
<td width="54%">
  <img src="../../docs/assets/feature-router.png" alt="路由 Router 视图：默认路由组、quota_first 自定义路由组与模型别名映射" width="100%" />
</td>
</tr>
<tr>
<td width="46%" valign="middle">

### 多密钥网关与一键接入

为不同客户端签发、轮换、禁用或撤销独立的 `sk-vg-...` API 密钥，按天和按月隔离统计请求数、Token 消耗与费用。集中管理 LAN、Local 与公网隧道域名入口，并提供支持各协议的一键复制接入代码片段。

</td>
<td width="54%">
  <img src="../../docs/assets/feature-gateway.png" alt="网关 Gateway 视图：可复制入口地址、多客户端 sk-vg 密钥与一键接入示例" width="100%" />
</td>
</tr>
<tr>
<td width="46%" valign="middle">

### 请求轨迹、深色模式与中英切换

按类型（`TTS` / `STT` / `101 WS` Realtime）、通道或状态筛选调用流水，点击任意记录即可查看完整的上游多跳尝试轨迹。侧边栏支持折叠为图标栏，搭配 `⌘K` 命令跳转、浅色/深色主题切换与即时 `中文 / EN` 双语界面。

</td>
<td width="54%">
  <img src="../../docs/assets/feature-logs-dark.png" alt="深色模式下的调用流水 Logs 视图：展示 TTS、REALTIME 101 WS、STT 调用记录与改道状态" width="100%" />
</td>
</tr>
</table>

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
OpenAI   (/v1/audio/*, /v1/models, /v1/realtime WS)  ┐                     ┌── Gemini      (AI Studio / Vertex + :streamGenerateContent)
Gemini   (/v1beta/models/{m}:generateContent|stream) ├──▶ Canonical IR ──┼── MiniMax     (t2a_v2 同步 & hex SSE + speech_to_text)
MiniMax  (/v1/t2a_v2, /v1/speech_to_text)            │    (:8091 Bridge)   ├── OpenAI      (/v1/audio/transcriptions + /v1/realtime WS + 兼容中转站)
MiMo     (/v1/chat/completions audio 同步/SSE & STT) ┘         ▲           └── 小米 MiMo   (mimo-v2.5-tts SSE + mimo-v2.6-pro input_audio)
                                                               │
operator ── HTTP LAN / Tailscale ──────────────────▶ Admin   (:8092) ──▶ SQLite WAL (channels, ledger, route_groups, model_aliases, gateway_tokens)
```

### 路由优先级规则

1. **精确模型别名**（`model_aliases` 表）——优先把自定义模型名（如 `tts-hd-cn`）精确映射到指定协议、上游模型与音色。
2. **自定义路由组**（`route_groups` 表）——请求 `model` 命中 `<slug>` 或 `group/<slug>` 时，按组内 `priority` / `quota_first` 策略与成员覆盖参数调度。
3. **显式协议前缀**：
   - `mimo-*` 或 `xiaomi/*` -> 小米 MiMo（自动剥离 `xiaomi/`）
   - `speech-*`、`asr-*` 或 `minimax*` -> MiniMax
   - `openai/*`、`gpt-4o*transcribe*`、`gpt-transcribe*` 或 `gpt-realtime*` -> OpenAI 池（自动剥离 `openai/`；`openai/*` TTS 仅命中开启了 `tts` 能力的兼容中转站通道）
   - `gemini-*` -> 优先走 Gemini 池（开启回退时可跨协议兜底）
4. **默认路由链**——入站兼容占位符（`tts-1`、`tts-1-hd`、`gpt-4o-mini-tts` 含日期快照）、`whisper-1` 或省略 `model` 按 `default` 路由组顺序依次尝试（默认 `gemini -> minimax -> openai -> xiaomi_mimo`）。官方 OpenAI 通道默认仅启用 `stt` 能力（保留 `/v1/realtime` 实时语音），TTS 会自动调度至 Gemini / MiniMax / 小米 MiMo；响应头 `x-voice-provider` 会返回实际命中的 `<protocol>:<channel>`。

---

## 快速开始

### Docker 镜像（GHCR）

```bash
docker run -d \
  --name voice-gateway \
  -p 8091:8090 \
  -p 127.0.0.1:8092:8092 \
  -v voice-gateway-data:/data \
  -e GATEWAY_API_KEY="请替换为你的网关主密钥" \
  -e ADMIN_PASSWORD="请替换为你的管理台密码" \
  ghcr.io/hqwuzhaoyi/voice-gateway:main
```

启动后访问 `http://127.0.0.1:8092/` 即可在页面中录入上游 Key、配置路由组并签发客户端 `sk-vg-...` Token。

### Docker Compose

```bash
cp .env.example .env   # 配置 GATEWAY_API_KEY / ADMIN_PASSWORD 及可选初始化密钥
docker compose up -d --build
```

仓库内置的 [docker-compose.yml](../../docker-compose.yml) 将宿主机 `:8091` 映射到容器 `:8090` 网关端口，`:8092` 暴露管理控制台，并通过命名卷 `voice-gateway-data` 持久化 `/data/gateway.db`。

### 调用示例

```bash
# OpenAI 兼容 TTS 合成
curl -sS -X POST http://127.0.0.1:8091/v1/audio/speech \
  -H "Authorization: Bearer $GATEWAY_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model":"tts-1","voice":"coral","input":"你好，voice-gateway","response_format":"mp3"}' \
  --output speech.mp3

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
  - `POST /v1/audio/speech` — OpenAI 同步（`mp3` / `wav` / `opus` / `pcm`）与 SSE 流式（`stream_format: "sse"`）
  - `POST /v1/audio/transcriptions`、`POST /v1/audio/translations` — OpenAI 语音识别与翻译
  - `GET /v1/realtime` — OpenAI Realtime WebSocket 代理（支持握手前多通道容灾切换与 `101` 日志记录）
  - `POST /v1beta/models/{model}:generateContent` & `:streamGenerateContent` — Gemini 原生入站
  - `POST /v1/t2a_v2`、`POST /v1/speech_to_text` — MiniMax 原生入站
  - `POST /v1/chat/completions` — 小米 MiMo 音频输出与 `input_audio` 转写
  - `GET /v1/models` — 全协议与路由组可用模型清单（需鉴权）
  - `GET /v1/quota` — 当月 UTC 额度消耗汇总（Key 严格脱敏）
  - `GET /healthz` — 存活探针
- **管理控制台（`:8092`，仅限局域网 / Tailscale 内网访问）**
  - 5 个主视图：**总览** (`?tab=overview`)、**供应商 Provider** (`?tab=providers`)、**路由 Router** (`?tab=routing`)、**网关** (`?tab=gateway`)、**调用流水** (`?tab=logs`)
  - 全部管理接口位于 `/api/admin/*`（HttpOnly Cookie 会话认证）

---

## 环境变量配置

<details>
<summary>展开查看完整环境变量说明</summary>

| 环境变量                | 默认值                                      | 说明                                                               |
| ----------------------- | ------------------------------------------- | ------------------------------------------------------------------ |
| `LISTEN_ADDR`           | `0.0.0.0:8090`                              | 多协议网关监听地址                                                 |
| `ADMIN_LISTEN_ADDR`     | `0.0.0.0:8092`（设为 `disabled` 关闭）      | 独立管理台与 `/api/admin/*` 监听地址                               |
| `ADMIN_PASSWORD`        | （未设时回退至 `GATEWAY_API_KEY`）          | `:8092` 管理台登录密码                                             |
| `ADMIN_STATIC_DIR`      | `/usr/local/share/voice-gateway/web`        | 导出的 Next.js 管理台静态文件目录                                  |
| `GATEWAY_DB_PATH`       | `/data/gateway.db`                          | SQLite WAL 数据库路径                                              |
| `GATEWAY_API_KEY`       | （未设则不鉴权）                            | `:8091` 主鉴权密钥（可与 `sk-vg-...` 客户端密钥共存）              |
| `GATEWAY_PUBLIC_URL`    | （空）                                      | 可选公网/隧道地址，展示于 `:8092`「网关」页                        |
| `ROUTING_ORDER`         | `gemini,minimax,openai,xiaomi_mimo`         | 首次初始化的默认协议链顺序（之后可在 `:8092` 热修改）              |
| `GEMINI_KEYS`           | （首次初始化导入）                          | 逗号分隔 `name:limit_usd:api_key` Gemini 通道池                    |
| `GEMINI_API_BASE`       | `https://generativelanguage.googleapis.com` | Gemini 默认 API Base                                               |
| `GEMINI_TTS_MODEL`      | `gemini-3.8-flash-tts`                      | Gemini 默认 TTS 模型                                               |
| `GEMINI_STT_MODEL`      | `gemini-3.8-flash`                          | Gemini 默认 STT 模型                                               |
| `GEMINI_TTS_VOICE`      | `Aoede`                                     | Gemini 默认音色                                                    |
| `GEMINI_QUOTA_FILE`     | `/data/quota.json`                          | 旧版 JSON 账本路径（首次迁移时单向无损导入）                       |
| `OPENAI_KEYS`           | （首次初始化导入）                          | 逗号分隔 `name:limit_usd:api_key` OpenAI / 兼容中转池              |
| `OPENAI_API_KEY`        | （单 Key 兜底）                             | 当 `OPENAI_KEYS` 为空时的单 Key 种子                               |
| `OPENAI_API_BASE`       | `https://api.openai.com/v1`                 | OpenAI / 兼容中转默认 Base URL                                     |
| `OPENAI_TTS_MODEL`      | `（空，已下线）`                            | 可选；仅第三方 OpenAI 兼容中转站需配置自定义 TTS 模型                  |
| `OPENAI_STT_MODEL`      | `gpt-transcribe`                            | OpenAI 默认 STT 模型                                               |
| `OPENAI_TTS_VOICE`      | `coral`                                     | OpenAI 默认音色                                                    |
| `MINIMAX_API_KEY`       | （首次初始化导入）                          | MiniMax 平台 API Key                                               |
| `MINIMAX_API_BASE`      | `https://api.minimaxi.com`                  | MiniMax API Base URL                                               |
| `MINIMAX_MODEL`         | `asr-1.0`                                   | MiniMax 默认 ASR 模型                                              |
| `MINIMAX_TTS_MODEL`     | `speech-2.8-turbo`                          | MiniMax 默认 TTS 模型                                              |
| `MINIMAX_VOICE`         | `female-shaonv`                             | MiniMax 默认音色                                                   |
| `XIAOMI_MIMO_KEYS`      | （首次初始化导入）                          | 逗号分隔 `name:limit_usd:api_key` 小米 MiMo 通道                   |
| `MIMO_API_KEY`          | （单 Key 兜底）                             | 小米 MiMo 单 Key（同时兼容 `XIAOMI_MIMO_API_KEY`）                 |
| `XIAOMI_MIMO_API_BASE`  | `https://api.xiaomimimo.com/v1`             | 小米 MiMo 按量或 Token Plan CN 地址                                |
| `XIAOMI_MIMO_TTS_MODEL` | `mimo-v2.5-tts`                             | 小米 MiMo 默认 TTS 模型                                            |
| `XIAOMI_MIMO_STT_MODEL` | `mimo-v2.6-pro`                             | 小米 MiMo 默认 STT 模型                                            |
| `XIAOMI_MIMO_TTS_VOICE` | `冰糖`                                      | 小米 MiMo 默认音色（`冰糖`、`茉莉`、`苏打`、`白桦`、`Mia` 等）     |

</details>

---

## 本地开发与构建验证

```bash
cargo test                                  # 运行 Rust 单元测试、SQLite 迁移与容灾集成测试
cargo clippy --all-targets -- -D warnings   # 检查 Rust 代码规范
cd web && pnpm typecheck && pnpm build      # 检查 TypeScript 类型并导出管理台静态产物
```

当上游不原生输出 Opus 格式时，网关会在运行时通过 `ffmpeg` 进行转码；运行 Opus 相关单测与转码也需确保 `PATH` 中已安装 `ffmpeg`。

## 许可证

[MIT](../../LICENSE)
