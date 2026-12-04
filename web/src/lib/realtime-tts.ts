const SAMPLE_RATE = 24000;
const CONNECT_TIMEOUT_MS = 15000;
const STREAM_TIMEOUT_MS = 90000;

export const BASE_REALTIME_TTS_INSTRUCTIONS =
  "请严格逐字朗读用户提供的文本，不要添加、省略、解释或改写任何内容。";

export type RealtimeStreamStage = "connecting" | "configuring" | "streaming";

export interface RealtimeStreamProgress {
  stage: RealtimeStreamStage;
  chunkCount: number;
  firstAudioMs: number | null;
  audioDurationSec: number;
  transcript: string;
}

export interface RealtimeTtsCompletion {
  blob: Blob;
  url: string;
  model: string;
  firstAudioMs: number | null;
  totalMs: number;
  audioDurationSec: number;
  chunkCount: number;
  transcript: string;
}

export interface StartRealtimeTtsParams {
  model: string;
  voice: string;
  text: string;
  instructions?: string;
  channelId?: number;
  audioCtx: AudioContext;
}

export interface StartRealtimeTtsCallbacks {
  onProgress?: (progress: RealtimeStreamProgress) => void;
  onComplete: (result: RealtimeTtsCompletion) => void;
  onError: (message: string) => void;
}

export interface RealtimeTtsHandle {
  stop: () => void;
}

/**
 * Decode a base64-encoded binary payload into raw bytes.
 */
function decodeBase64Bytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) {
    bytes[i] = bin.charCodeAt(i);
  }
  return bytes;
}

/**
 * Wrap mono 16-bit signed little-endian PCM chunks in a canonical RIFF/WAVE container.
 */
export function encodePcm16ToWavBlob(
  chunks: Uint8Array[],
  sampleRate = SAMPLE_RATE,
): Blob {
  let rawBytes = 0;
  for (const chunk of chunks) {
    rawBytes += chunk.byteLength;
  }
  const dataBytes = rawBytes - (rawBytes % 2);
  const buffer = new ArrayBuffer(44 + dataBytes);
  const view = new DataView(buffer);

  const writeAscii = (offset: number, str: string) => {
    for (let i = 0; i < str.length; i += 1) {
      view.setUint8(offset + i, str.charCodeAt(i));
    }
  };

  writeAscii(0, "RIFF");
  view.setUint32(4, 36 + dataBytes, true);
  writeAscii(8, "WAVE");
  writeAscii(12, "fmt ");
  view.setUint32(16, 16, true); // PCM fmt subchunk size
  view.setUint16(20, 1, true); // Linear PCM format
  view.setUint16(22, 1, true); // Mono
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true); // Byte rate
  view.setUint16(32, 2, true); // Block align
  view.setUint16(34, 16, true); // Bits per sample
  writeAscii(36, "data");
  view.setUint32(40, dataBytes, true);

  const out = new Uint8Array(buffer, 44);
  let offset = 0;
  for (const chunk of chunks) {
    if (offset >= dataBytes) break;
    const take = Math.min(chunk.byteLength, dataBytes - offset);
    out.set(chunk.subarray(0, take), offset);
    offset += take;
  }

  return new Blob([buffer], { type: "audio/wav" });
}

/**
 * Detect upstream rejection of the GA Realtime session schema so we can seamlessly
 * fall back once to the Beta/legacy session.update shape.
 */
export function isGASchemaRejection(code: string, param: string, message: string): boolean {
  const lowerParam = param.toLowerCase();
  const lowerMsg = message.toLowerCase();
  const lowerCode = code.toLowerCase();

  const gaMarkers = [
    "session.type",
    "output_modalities",
    "session.audio",
    "audio.output",
    "output.format",
  ];
  if (gaMarkers.some((marker) => lowerParam.includes(marker) || lowerMsg.includes(marker))) {
    return true;
  }
  return (
    lowerCode === "unknown_parameter" &&
    (lowerParam === "audio" ||
      lowerMsg.includes("'audio'") ||
      lowerMsg.includes('"audio"') ||
      lowerMsg.includes("'type'") ||
      lowerMsg.includes('"type"'))
  );
}

export function buildRealtimeInstructions(customInstructions?: string): string {
  const trimmed = customInstructions?.trim();
  if (!trimmed) return BASE_REALTIME_TTS_INSTRUCTIONS;
  return `${BASE_REALTIME_TTS_INSTRUCTIONS}\n语气与风格要求：${trimmed}`;
}

export function buildRealtimeSessionUpdate(opts: {
  voice: string;
  instructions: string;
  legacy: boolean;
}) {
  if (opts.legacy) {
    return {
      type: "session.update",
      session: {
        modalities: ["audio", "text"],
        voice: opts.voice,
        output_audio_format: "pcm16",
        instructions: opts.instructions,
      },
    };
  }
  return {
    type: "session.update",
    session: {
      type: "realtime",
      output_modalities: ["audio"],
      instructions: opts.instructions,
      audio: {
        output: {
          format: { type: "audio/pcm", rate: SAMPLE_RATE },
          voice: opts.voice,
        },
      },
    },
  };
}

export function buildRealtimeResponseCreate(legacy: boolean) {
  return {
    type: "response.create",
    response: legacy
      ? { modalities: ["audio", "text"] }
      : { output_modalities: ["audio"] },
  };
}

/**
 * Open a Realtime WS TTS session over `/api/admin/test/realtime`, stream 24kHz PCM16
 * chunks through the provided `AudioContext` as they arrive, and produce a replayable WAV blob
 * on `response.done`. Caller must create/resume `audioCtx` synchronously inside a user gesture.
 */
export function startRealtimeTtsStream(
  params: StartRealtimeTtsParams,
  callbacks: StartRealtimeTtsCallbacks,
): RealtimeTtsHandle {
  const startedAt = performance.now();
  const wsProto = window.location.protocol === "https:" ? "wss:" : "ws:";
  const query = new URLSearchParams({ model: params.model });
  if (params.channelId !== undefined && Number.isFinite(params.channelId)) {
    query.set("channel_id", String(params.channelId));
  }
  const wsUrl = `${wsProto}//${window.location.host}/api/admin/test/realtime?${query.toString()}`;
  const fullInstructions = buildRealtimeInstructions(params.instructions);

  let ws: WebSocket | null = null;
  let useLegacySchema = false;
  let didRetryLegacy = false;
  let promptSent = false;
  let settled = false;
  let stopped = false;

  const pcmChunks: Uint8Array[] = [];
  const activeSources = new Set<AudioBufferSourceNode>();
  let leftoverByte: number | null = null;
  let totalPcmBytes = 0;
  let chunkCount = 0;
  let firstAudioMs: number | null = null;
  let transcript = "";
  let nextPlayTime = params.audioCtx.currentTime;

  let connectTimer: number | null = null;
  let streamTimer: number | null = null;
  let closeCtxTimer: number | null = null;

  const clearTimers = () => {
    if (connectTimer !== null) {
      window.clearTimeout(connectTimer);
      connectTimer = null;
    }
    if (streamTimer !== null) {
      window.clearTimeout(streamTimer);
      streamTimer = null;
    }
  };

  const closeAudioContextSoon = (delayMs: number) => {
    if (closeCtxTimer !== null) {
      window.clearTimeout(closeCtxTimer);
    }
    closeCtxTimer = window.setTimeout(() => {
      closeCtxTimer = null;
      if (params.audioCtx.state !== "closed") {
        void params.audioCtx.close().catch(() => {});
      }
    }, Math.max(0, delayMs));
  };

  const emitProgress = (stage: RealtimeStreamStage) => {
    callbacks.onProgress?.({
      stage,
      chunkCount,
      firstAudioMs,
      audioDurationSec: totalPcmBytes / (SAMPLE_RATE * 2),
      transcript,
    });
  };

  const fail = (message: string) => {
    if (settled || stopped) return;
    settled = true;
    clearTimers();
    for (const src of activeSources) {
      try {
        src.stop();
      } catch {
        // already ended
      }
    }
    activeSources.clear();
    if (ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) {
      try {
        ws.close(1000, "error");
      } catch {
        // ignore close failures
      }
    }
    closeAudioContextSoon(50);
    callbacks.onError(message);
  };

  const schedulePcmChunk = (bytes: Uint8Array) => {
    if (bytes.byteLength === 0) return;

    let combined = bytes;
    if (leftoverByte !== null) {
      combined = new Uint8Array(bytes.byteLength + 1);
      combined[0] = leftoverByte;
      combined.set(bytes, 1);
      leftoverByte = null;
    }
    if (combined.byteLength % 2 === 1) {
      leftoverByte = combined[combined.byteLength - 1];
      combined = combined.subarray(0, combined.byteLength - 1);
    }
    if (combined.byteLength === 0) return;

    pcmChunks.push(combined);
    totalPcmBytes += combined.byteLength;
    chunkCount += 1;
    if (firstAudioMs === null) {
      firstAudioMs = Math.max(1, Math.round(performance.now() - startedAt));
    }

    const sampleCount = combined.byteLength / 2;
    const view = new DataView(combined.buffer, combined.byteOffset, combined.byteLength);
    const audioBuf = params.audioCtx.createBuffer(1, sampleCount, SAMPLE_RATE);
    const channelData = audioBuf.getChannelData(0);
    for (let i = 0; i < sampleCount; i += 1) {
      channelData[i] = view.getInt16(i * 2, true) / 32768;
    }

    if (params.audioCtx.state === "suspended") {
      void params.audioCtx.resume().catch(() => {});
    }
    const src = params.audioCtx.createBufferSource();
    src.buffer = audioBuf;
    src.connect(params.audioCtx.destination);
    const startAt = Math.max(params.audioCtx.currentTime + 0.02, nextPlayTime);
    src.start(startAt);
    nextPlayTime = startAt + audioBuf.duration;
    activeSources.add(src);
    src.onended = () => {
      activeSources.delete(src);
    };
  };

  const sendJson = (payload: unknown) => {
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify(payload));
    }
  };

  const sendPromptAndGenerate = () => {
    if (promptSent) return;
    promptSent = true;
    sendJson({
      type: "conversation.item.create",
      item: {
        type: "message",
        role: "user",
        content: [{ type: "input_text", text: params.text }],
      },
    });
    sendJson(buildRealtimeResponseCreate(useLegacySchema));
    emitProgress("streaming");
  };

  emitProgress("connecting");
  connectTimer = window.setTimeout(() => {
    fail("Realtime WebSocket 连接或会话握手超时 (15s)");
  }, CONNECT_TIMEOUT_MS);
  streamTimer = window.setTimeout(() => {
    fail("Realtime 流式合成超时 (90s)");
  }, STREAM_TIMEOUT_MS);

  try {
    ws = new WebSocket(wsUrl);
  } catch (err) {
    fail(err instanceof Error ? err.message : "无法发起 WebSocket 连接");
    return {
      stop: () => {
        stopped = true;
      },
    };
  }

  ws.onopen = () => {
    if (stopped || settled) return;
    emitProgress("configuring");
    sendJson(
      buildRealtimeSessionUpdate({
        voice: params.voice,
        instructions: fullInstructions,
        legacy: useLegacySchema,
      }),
    );
  };

  ws.onmessage = (event) => {
    if (stopped || settled || typeof event.data !== "string") return;
    let ev: Record<string, unknown>;
    try {
      ev = JSON.parse(event.data) as Record<string, unknown>;
    } catch {
      return;
    }

    const type = typeof ev.type === "string" ? ev.type : "";
    if (type === "session.updated") {
      if (connectTimer !== null) {
        window.clearTimeout(connectTimer);
        connectTimer = null;
      }
      sendPromptAndGenerate();
      return;
    }

    if (
      (type === "response.output_audio.delta" || type === "response.audio.delta") &&
      typeof ev.delta === "string"
    ) {
      if (connectTimer !== null) {
        window.clearTimeout(connectTimer);
        connectTimer = null;
      }
      try {
        schedulePcmChunk(decodeBase64Bytes(ev.delta));
        emitProgress("streaming");
      } catch {
        // ignore malformed delta chunk
      }
      return;
    }

    if (
      (type === "response.output_audio_transcript.delta" ||
        type === "response.audio_transcript.delta") &&
      typeof ev.delta === "string"
    ) {
      transcript += ev.delta;
      emitProgress("streaming");
      return;
    }

    if (type === "response.done") {
      const responseObj =
        ev.response && typeof ev.response === "object"
          ? (ev.response as Record<string, unknown>)
          : null;
      if (responseObj?.status === "failed") {
        const details =
          responseObj.status_details && typeof responseObj.status_details === "object"
            ? (responseObj.status_details as Record<string, unknown>)
            : null;
        const errObj =
          details?.error && typeof details.error === "object"
            ? (details.error as Record<string, unknown>)
            : null;
        const msg =
          typeof errObj?.message === "string" && errObj.message.trim()
            ? errObj.message
            : "Realtime 生成失败";
        fail(msg);
        return;
      }

      if (pcmChunks.length === 0) {
        fail("Realtime 会话已结束，但未收到任何音频分片");
        return;
      }

      settled = true;
      clearTimers();
      try {
        ws?.close(1000, "done");
      } catch {
        // ignore close errors
      }
      const blob = encodePcm16ToWavBlob(pcmChunks, SAMPLE_RATE);
      const url = URL.createObjectURL(blob);
      const remainingAudioMs = Math.max(
        0,
        (nextPlayTime - params.audioCtx.currentTime) * 1000,
      );
      closeAudioContextSoon(remainingAudioMs + 250);
      callbacks.onComplete({
        blob,
        url,
        model: params.model,
        firstAudioMs,
        totalMs: Math.max(1, Math.round(performance.now() - startedAt)),
        audioDurationSec: totalPcmBytes / (SAMPLE_RATE * 2),
        chunkCount,
        transcript,
      });
      return;
    }

    if (type === "error") {
      const errObj =
        ev.error && typeof ev.error === "object"
          ? (ev.error as Record<string, unknown>)
          : {};
      const code = typeof errObj.code === "string" ? errObj.code : "";
      const param = typeof errObj.param === "string" ? errObj.param : "";
      const message =
        typeof errObj.message === "string" && errObj.message.trim()
          ? errObj.message
          : "Realtime 服务返回未知错误";

      if (
        !promptSent &&
        !useLegacySchema &&
        !didRetryLegacy &&
        isGASchemaRejection(code, param, message)
      ) {
        useLegacySchema = true;
        didRetryLegacy = true;
        sendJson(
          buildRealtimeSessionUpdate({
            voice: params.voice,
            instructions: fullInstructions,
            legacy: true,
          }),
        );
        return;
      }

      fail(message);
    }
  };

  ws.onerror = () => {
    fail("WebSocket 连接失败（请检查 OpenAI 通道可用性或管理台会话状态）");
  };

  ws.onclose = (ev) => {
    if (settled || stopped) return;
    const reason = ev.reason?.trim();
    fail(
      reason
        ? `WebSocket 连接已关闭 (${ev.code}: ${reason})`
        : `WebSocket 连接意外关闭 (code ${ev.code})`,
    );
  };

  return {
    stop: () => {
      if (stopped) return;
      stopped = true;
      clearTimers();
      for (const src of activeSources) {
        try {
          src.stop();
        } catch {
          // already ended
        }
      }
      activeSources.clear();
      if (ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) {
        try {
          ws.close(1000, "cancelled");
        } catch {
          // ignore
        }
      }
      closeAudioContextSoon(50);
    },
  };
}
