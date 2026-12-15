"use client";

import { Mic, Play, Radio, Square, Upload, Volume2 } from "lucide-react";
import { useMotionValue } from "motion/react";
import { useEffect, useMemo, useRef, useState, type ChangeEvent } from "react";
import { VoiceNote } from "@/components/agents/voice-note";
import { AnimatedBadge } from "@/components/motion/animated-badge";
import { Button } from "@/components/motion/button/base";
import { StatefulButton, type ButtonState } from "@/components/motion/button/stateful";
import { Input } from "@/components/motion/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/motion/select";
import {
  api,
  type AdminSettings,
  type ChannelItem,
  type ProviderModelSpec,
  type ProviderSummaryItem,
  type ProviderVoiceSpec,
  type TestSttResult,
  type TestTtsResult,
} from "@/lib/api";
import {
  startRealtimeTtsStream,
  type RealtimeStreamProgress,
  type RealtimeTtsHandle,
} from "@/lib/realtime-tts";
import {
  useAppI18n,
  type AppLocale,
} from "@/lib/app-i18n";
import {
  GEMINI_FEMALE_VOICES,
  OPENAI_FEMALE_VOICES,
  XIAOMI_MIMO_VOICES,
  type ProtocolKind,
  formatUsd,
  getProviderMeta,
  isDeprecatedOpenAiTtsModel,
} from "./types";

export const VOICE_GENDER_LABELS: Record<string, string> = {
  female: "女声",
  male: "男声",
  neutral: "中性",
};

export function getGenderLabels(lang: AppLocale): Record<string, string> {
  return lang === "en"
    ? { female: "Female", male: "Male", neutral: "Neutral" }
    : VOICE_GENDER_LABELS;
}

const DEFAULT_SAMPLE_ZH = "你好，这是来自 voice-gateway 管理台的实时语音合成与回环测试。";
const DEFAULT_SAMPLE_EN = "Hello, this is a live speech synthesis and STT roundtrip test from voice-gateway.";

const FALLBACK_MODELS: Record<ProtocolKind, ProviderModelSpec[]> = {
  gemini: [
    {
      id: "gemini-3.8-flash-tts",
      kind: "tts",
      capabilities: ["tts", "sse"],
      is_default: true,
      note: "Gemini 3.8 Flash TTS（低延迟高性价比）",
    },
    {
      id: "gemini-3.8-flash-lite-tts",
      kind: "tts",
      capabilities: ["tts", "sse"],
      is_default: false,
      note: "Gemini 3.8 Flash-Lite TTS（极速轻量）",
    },
    {
      id: "gemini-2.5-flash-preview-tts",
      kind: "tts",
      capabilities: ["tts", "sse"],
      is_default: false,
      note: "Gemini 2.5 Flash Preview TTS",
    },
    {
      id: "gemini-2.5-pro-preview-tts",
      kind: "tts",
      capabilities: ["tts", "sse"],
      is_default: false,
      note: "Gemini 2.5 Pro Preview TTS（高表现力）",
    },
    {
      id: "gemini-3.8-flash",
      kind: "stt",
      capabilities: ["stt"],
      is_default: true,
      note: "Gemini 3.8 Flash 语音理解转写",
    },
    {
      id: "gemini-2.5-flash",
      kind: "stt",
      capabilities: ["stt"],
      is_default: false,
      note: "Gemini 2.5 Flash 语音理解转写",
    },
  ],
  openai: [
    {
      id: "gpt-transcribe",
      kind: "stt",
      capabilities: ["stt"],
      is_default: true,
      note: "OpenAI 通用高精度语音转写",
    },
    {
      id: "gpt-4o-mini-transcribe",
      kind: "stt",
      capabilities: ["stt"],
      is_default: false,
      note: "OpenAI 轻量快速语音转写",
    },
    {
      id: "gpt-4o-transcribe",
      kind: "stt",
      capabilities: ["stt"],
      is_default: false,
      note: "OpenAI GPT-4o 旗舰语音转写",
    },
    {
      id: "gpt-realtime-2.1-mini",
      kind: "realtime",
      capabilities: ["realtime", "ws", "tts", "stt"],
      is_default: true,
      note: "OpenAI Realtime WebSocket 默认实时语音与转写模型",
    },
    {
      id: "gpt-realtime",
      kind: "realtime",
      capabilities: ["realtime", "ws", "tts", "stt"],
      is_default: false,
      note: "OpenAI Realtime 全双工实时语音模型",
    },
  ],
  minimax: [
    {
      id: "speech-2.8-turbo",
      kind: "tts",
      capabilities: ["tts", "sse"],
      is_default: true,
      note: "MiniMax Speech 2.8 Turbo（低延迟流式）",
    },
    {
      id: "speech-2.8-hd",
      kind: "tts",
      capabilities: ["tts", "sse"],
      is_default: false,
      note: "MiniMax Speech 2.8 HD（高保真音质）",
    },
    {
      id: "asr-1.0",
      kind: "stt",
      capabilities: ["stt"],
      is_default: true,
      note: "MiniMax ASR 1.0 语音识别",
    },
  ],
  xiaomi_mimo: [
    {
      id: "mimo-v2.5-tts",
      kind: "tts",
      capabilities: ["tts", "sse"],
      is_default: true,
      note: "小米 MiMo v2.5 TTS（支持 SSE 与语气指令）",
    },
    {
      id: "mimo-v2.5-tts-voicedesign",
      kind: "tts",
      capabilities: ["tts", "sse"],
      is_default: false,
      note: "小米 MiMo 自由音色设计模型",
    },
    {
      id: "mimo-v2.6-pro",
      kind: "stt",
      capabilities: ["stt"],
      is_default: true,
      note: "小米 MiMo v2.6 Pro 多模态语音理解",
    },
  ],
};

const FALLBACK_MINIMAX_VOICES: ProviderVoiceSpec[] = [
  { id: "female-shaonv", label: "少女音色", gender: "female", note: "清甜自然少女声（默认）", is_default: true },
  { id: "female-yujie", label: "御姐音色", gender: "female", note: "成熟知性御姐声", is_default: false },
  { id: "female-chengshu", label: "成熟女声", gender: "female", note: "稳重端庄女声", is_default: false },
  { id: "female-tianmei", label: "甜美女声", gender: "female", note: "温柔甜美亲切女声", is_default: false },
  { id: "male-qn-qingse", label: "青涩男声", gender: "male", note: "清朗青年男声", is_default: false },
  { id: "male-qn-jingying", label: "精英男声", gender: "male", note: "干练磁性商务男声", is_default: false },
  { id: "audiobook_female_1", label: "有声书女声", gender: "female", note: "长文本叙事有声书女声", is_default: false },
  { id: "audiobook_male_1", label: "有声书男声", gender: "male", note: "长文本叙事有声书男声", is_default: false },
];

export function getProviderDefaultModels(
  protocol: ProtocolKind,
  settings: AdminSettings,
): { apiBase: string; ttsModel: string; sttModel: string; defaultVoice: string } {
  switch (protocol) {
    case "gemini":
      return {
        apiBase: settings.gemini_api_base,
        ttsModel: settings.gemini_tts_model,
        sttModel: settings.gemini_stt_model,
        defaultVoice: settings.gemini_default_voice,
      };
    case "openai":
      return {
        apiBase: settings.openai_api_base,
        ttsModel: settings.openai_tts_model,
        sttModel: settings.openai_stt_model,
        defaultVoice: settings.openai_default_voice,
      };
    case "minimax":
      return {
        apiBase: settings.minimax_api_base,
        ttsModel: settings.minimax_tts_model,
        sttModel: settings.minimax_stt_model,
        defaultVoice: settings.minimax_default_voice,
      };
    case "xiaomi_mimo":
      return {
        apiBase: settings.xiaomi_mimo_api_base,
        ttsModel: settings.xiaomi_mimo_tts_model,
        sttModel: settings.xiaomi_mimo_stt_model,
        defaultVoice: settings.xiaomi_mimo_default_voice,
      };
  }
}

export function getProviderCatalogModels(
  protocol: ProtocolKind,
  summary: ProviderSummaryItem | undefined,
  settings: AdminSettings,
): ProviderModelSpec[] {
  if (summary && summary.models.length > 0) {
    return summary.models;
  }
  const defaults = getProviderDefaultModels(protocol, settings);
  const base = FALLBACK_MODELS[protocol];
  const effectiveTtsDefault =
    protocol === "openai" && isDeprecatedOpenAiTtsModel(defaults.ttsModel)
      ? ""
      : defaults.ttsModel;
  const mapped = base.map((m) => ({
    ...m,
    is_default:
      m.kind === "realtime"
        ? m.is_default
        : (m.kind === "tts" && m.id === effectiveTtsDefault) ||
          (m.kind === "stt" && m.id === defaults.sttModel),
  }));
  if (effectiveTtsDefault && !mapped.some((m) => m.id === effectiveTtsDefault)) {
    mapped.unshift({
      id: effectiveTtsDefault,
      kind: "tts",
      capabilities: ["tts"],
      is_default: true,
      note: "当前默认 TTS 模型",
    });
  }
  if (defaults.sttModel && !mapped.some((m) => m.id === defaults.sttModel)) {
    mapped.push({
      id: defaults.sttModel,
      kind: "stt",
      capabilities: ["stt"],
      is_default: true,
      note: "当前默认 STT 模型",
    });
  }
  return mapped;
}

export function getProviderCatalogVoices(
  protocol: ProtocolKind,
  summary: ProviderSummaryItem | undefined,
  settings: AdminSettings,
): ProviderVoiceSpec[] {
  if (summary && summary.voices.length > 0) {
    return summary.voices;
  }
  const defaults = getProviderDefaultModels(protocol, settings);
  if (protocol === "minimax") {
    return FALLBACK_MINIMAX_VOICES.map((v) => ({
      ...v,
      is_default: v.id === defaults.defaultVoice,
    }));
  }
  const list =
    protocol === "openai"
      ? OPENAI_FEMALE_VOICES
      : protocol === "xiaomi_mimo"
        ? XIAOMI_MIMO_VOICES
        : GEMINI_FEMALE_VOICES;
  const specs: ProviderVoiceSpec[] = list.map((v) => ({
    id: v.value,
    label: v.value,
    gender: "female",
    note: v.note,
    is_default: v.value === defaults.defaultVoice,
  }));
  if (defaults.defaultVoice && !specs.some((v) => v.id === defaults.defaultVoice)) {
    specs.unshift({
      id: defaults.defaultVoice,
      label: defaults.defaultVoice,
      gender: "neutral",
      note: "当前默认音色",
      is_default: true,
    });
  }
  return specs;
}

export interface SandboxAudioResult extends TestTtsResult {
  isRealtime?: boolean;
  firstAudioMs?: number | null;
  audioDurationSec?: number;
  chunkCount?: number;
  transcript?: string;
}

export interface ProviderSandboxProps {
  protocol: ProtocolKind;
  summary?: ProviderSummaryItem;
  channels: ChannelItem[];
  settings: AdminSettings;
  isActive?: boolean;
  selectedVoice?: string;
  onSelectedVoiceChange?: (voice: string) => void;
  onDataChanged: () => Promise<void>;
  notify: (status: "success" | "error" | "info", title: string, description?: string) => void;
}

export function ProviderSandbox({
  protocol,
  summary,
  channels,
  settings,
  isActive = true,
  selectedVoice,
  onSelectedVoiceChange,
  onDataChanged,
  notify,
}: ProviderSandboxProps) {
  const { lang, tr } = useAppI18n();
  const providerMeta = useMemo(() => getProviderMeta(lang), [lang]);
  const genderLabels = useMemo(() => getGenderLabels(lang), [lang]);
  const meta = providerMeta[protocol];
  const defaults = useMemo(
    () => getProviderDefaultModels(protocol, settings),
    [protocol, settings],
  );
  const catalogModels = useMemo(
    () => getProviderCatalogModels(protocol, summary, settings),
    [protocol, summary, settings],
  );
  const ttsModels = useMemo(
    () => catalogModels.filter((m) => m.kind === "tts"),
    [catalogModels],
  );
  const realtimeModels = useMemo(
    () => catalogModels.filter((m) => m.kind === "realtime"),
    [catalogModels],
  );
  const supportsRealtime = realtimeModels.length > 0;
  const sttModelName = useMemo(() => {
    const defStt = catalogModels.find((m) => m.kind === "stt" && m.is_default);
    return defStt?.id ?? summary?.stt_model ?? defaults.sttModel ?? meta.defaultStt;
  }, [catalogModels, summary?.stt_model, defaults.sttModel, meta.defaultStt]);

  const catalogVoices = useMemo(
    () => getProviderCatalogVoices(protocol, summary, settings),
    [protocol, summary, settings],
  );

  const enabledChannels = useMemo(
    () => channels.filter((c) => c.protocol === protocol && c.enabled && !c.exhausted),
    [channels, protocol],
  );

  const openaiHasTtsChannel = useMemo(() => {
    if (protocol !== "openai") return true;
    return enabledChannels.some((c) => {
      const parts = c.capabilities
        .split(",")
        .map((s) => s.trim().toLowerCase())
        .filter(Boolean);
      return parts.length === 0 || parts.includes("tts");
    });
  }, [protocol, enabledChannels]);

  const fallbackTtsDefault =
    protocol === "openai" && isDeprecatedOpenAiTtsModel(defaults.ttsModel)
      ? ""
      : defaults.ttsModel;

  const defaultTtsId =
    ttsModels.find((m) => m.is_default)?.id ??
    ttsModels[0]?.id ??
    fallbackTtsDefault ??
    meta.defaultTts;

  const defaultRealtimeId =
    realtimeModels.find((m) => m.is_default)?.id ??
    realtimeModels[0]?.id ??
    "gpt-realtime-2.1-mini";

  const defaultVoiceId =
    catalogVoices.find((v) => v.is_default)?.id ??
    catalogVoices[0]?.id ??
    defaults.defaultVoice ??
    meta.defaultVoice;

  const [ttsMode, setTtsMode] = useState<"http" | "realtime">(
    protocol === "openai" ? "realtime" : "http",
  );
  const [sampleText, setSampleText] = useState(
    lang === "en" ? DEFAULT_SAMPLE_EN : DEFAULT_SAMPLE_ZH,
  );
  const [selectedModel, setSelectedModel] = useState(defaultTtsId);
  const [selectedRealtimeModel, setSelectedRealtimeModel] = useState(defaultRealtimeId);
  const [internalVoice, setInternalVoice] = useState(selectedVoice ?? defaultVoiceId);
  const [selectedChannelId, setSelectedChannelId] = useState<string>("__auto__");
  const [format, setFormat] = useState<"mp3" | "wav" | "opus">("mp3");
  const [instructions, setInstructions] = useState("");
  const [ttsState, setTtsState] = useState<ButtonState>("idle");
  const [rtState, setRtState] = useState<ButtonState>("idle");
  const [rtStreaming, setRtStreaming] = useState(false);
  const [rtProgress, setRtProgress] = useState<RealtimeStreamProgress | null>(null);
  const [ttsResult, setTtsResult] = useState<SandboxAudioResult | null>(null);
  const [playing, setPlaying] = useState(false);
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const rtHandleRef = useRef<RealtimeTtsHandle | null>(null);

  const [sttState, setSttState] = useState<ButtonState>("idle");
  const [sttResult, setSttResult] = useState<TestSttResult | null>(null);
  const micLevel = useMotionValue(0);
  const recorderRef = useRef<MediaRecorder | null>(null);
  const chunksRef = useRef<Blob[]>([]);
  const streamRef = useRef<MediaStream | null>(null);
  const rafRef = useRef<number | null>(null);
  const audioCtxRef = useRef<AudioContext | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const activeVoice = selectedVoice ?? internalVoice;

  const updateVoice = (nextVoice: string) => {
    setInternalVoice(nextVoice);
    onSelectedVoiceChange?.(nextVoice);
  };

  useEffect(() => {
    setSampleText((prev) => {
      if (prev === DEFAULT_SAMPLE_ZH || prev === DEFAULT_SAMPLE_EN) {
        return lang === "en" ? DEFAULT_SAMPLE_EN : DEFAULT_SAMPLE_ZH;
      }
      return prev;
    });
  }, [lang]);

  useEffect(() => {
    if (ttsModels.length > 0 && !ttsModels.some((m) => m.id === selectedModel)) {
      setSelectedModel(defaultTtsId);
    }
  }, [ttsModels, selectedModel, defaultTtsId]);

  useEffect(() => {
    if (!supportsRealtime && ttsMode !== "http") {
      setTtsMode("http");
    }
  }, [supportsRealtime, ttsMode]);

  useEffect(() => {
    if (realtimeModels.length > 0 && !realtimeModels.some((m) => m.id === selectedRealtimeModel)) {
      setSelectedRealtimeModel(defaultRealtimeId);
    }
  }, [realtimeModels, selectedRealtimeModel, defaultRealtimeId]);

  useEffect(() => {
    if (selectedVoice !== undefined) {
      setInternalVoice(selectedVoice);
    } else if (!catalogVoices.some((v) => v.id === internalVoice)) {
      setInternalVoice(defaultVoiceId);
    }
  }, [selectedVoice, catalogVoices, internalVoice, defaultVoiceId]);

  useEffect(() => {
    if (
      selectedChannelId !== "__auto__" &&
      !enabledChannels.some((c) => String(c.id) === selectedChannelId)
    ) {
      setSelectedChannelId("__auto__");
    }
  }, [enabledChannels, selectedChannelId]);

  const stopMicHardware = () => {
    if (rafRef.current !== null) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
    streamRef.current?.getTracks().forEach((t) => t.stop());
    streamRef.current = null;
    if (audioCtxRef.current) {
      void audioCtxRef.current.close().catch(() => {});
      audioCtxRef.current = null;
    }
    micLevel.set(0);
  };

  const stopRealtimeStream = () => {
    rtHandleRef.current?.stop();
    rtHandleRef.current = null;
    setRtStreaming(false);
    setRtProgress(null);
  };

  useEffect(() => {
    if (!isActive) {
      if (audioRef.current && !audioRef.current.paused) {
        audioRef.current.pause();
        setPlaying(false);
      }
      stopRealtimeStream();
      if (rtState === "loading") {
        setRtState("idle");
      }
      if (recorderRef.current && recorderRef.current.state !== "inactive") {
        recorderRef.current.stop();
      }
      stopMicHardware();
    }
  }, [isActive]);

  useEffect(() => {
    return () => {
      rtHandleRef.current?.stop();
      rtHandleRef.current = null;
      if (recorderRef.current && recorderRef.current.state !== "inactive") {
        recorderRef.current.stop();
      }
      stopMicHardware();
    };
  }, []);

  useEffect(() => {
    return () => {
      if (ttsResult?.url) URL.revokeObjectURL(ttsResult.url);
    };
  }, [ttsResult]);

  const voiceOptions = useMemo(() => {
    if (!activeVoice || catalogVoices.some((v) => v.id === activeVoice)) {
      return catalogVoices;
    }
    return [
      {
        id: activeVoice,
        label: activeVoice,
        gender: "neutral",
        note: tr("当前选中音色", "Selected voice"),
        is_default: false,
      },
      ...catalogVoices,
    ];
  }, [catalogVoices, activeVoice, tr]);

  const modelOptions = useMemo(() => {
    if (!selectedModel || ttsModels.some((m) => m.id === selectedModel)) {
      return ttsModels;
    }
    return [
      {
        id: selectedModel,
        kind: "tts" as const,
        capabilities: ["tts"],
        is_default: false,
        note: tr("当前模型", "Current model"),
      },
      ...ttsModels,
    ];
  }, [ttsModels, selectedModel, tr]);

  const handleSynthesize = async () => {
    if (!sampleText.trim()) return;
    stopRealtimeStream();
    setTtsState("loading");
    setSttResult(null);
    setPlaying(false);
    try {
      const forceChannelId =
        selectedChannelId !== "__auto__" ? Number(selectedChannelId) : undefined;
      const res = await api.testTts({
        input: sampleText,
        model: selectedModel || undefined,
        voice: activeVoice || undefined,
        response_format: format,
        instructions: instructions.trim() || undefined,
        force_provider: protocol,
        force_channel_id:
          forceChannelId !== undefined && Number.isFinite(forceChannelId)
            ? forceChannelId
            : undefined,
      });
      setTtsResult((prev) => {
        if (prev?.url) URL.revokeObjectURL(prev.url);
        return res;
      });
      setTtsState("success");
      await onDataChanged();
      setTimeout(() => setTtsState("idle"), 1400);
    } catch (err) {
      setTtsState("error");
      notify(
        "error",
        tr(`${meta.label} TTS 合成失败`, `${meta.label} TTS synthesis failed`),
        err instanceof Error ? err.message : undefined,
      );
      setTimeout(() => setTtsState("idle"), 1600);
    }
  };

  const handleRealtimeSynthesize = () => {
    if (!sampleText.trim()) return;
    if (typeof window === "undefined" || typeof WebSocket === "undefined") {
      notify("error", tr("当前浏览器不支持 WebSocket", "WebSocket is not supported in this browser"));
      return;
    }
    const AudioCtx =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtx) {
      notify(
        "error",
        tr("当前浏览器不支持 Web Audio 流式播放", "Web Audio streaming is not supported in this browser"),
      );
      return;
    }

    stopRealtimeStream();
    if (audioRef.current && !audioRef.current.paused) {
      audioRef.current.pause();
    }
    setPlaying(false);
    setSttResult(null);
    setRtState("loading");
    setRtStreaming(true);

    const audioCtx = new AudioCtx();
    void audioCtx.resume().catch(() => {});

    const forceChannelId =
      selectedChannelId !== "__auto__" ? Number(selectedChannelId) : undefined;
    const activeChannel =
      forceChannelId !== undefined && Number.isFinite(forceChannelId)
        ? enabledChannels.find((c) => c.id === forceChannelId)
        : enabledChannels[0];

    rtHandleRef.current = startRealtimeTtsStream(
      {
        model: selectedRealtimeModel || defaultRealtimeId,
        voice: activeVoice || defaultVoiceId,
        text: sampleText.trim(),
        instructions: instructions.trim() || undefined,
        channelId:
          forceChannelId !== undefined && Number.isFinite(forceChannelId)
            ? forceChannelId
            : undefined,
        audioCtx,
      },
      {
        onProgress: (prog) => {
          setRtProgress(prog);
        },
        onComplete: (res) => {
          rtHandleRef.current = null;
          setRtStreaming(false);
          setRtProgress(null);
          setRtState("success");
          setTtsResult((prev) => {
            if (prev?.url) URL.revokeObjectURL(prev.url);
            return {
              blob: res.blob,
              url: res.url,
              contentType: "audio/wav",
              provider: activeChannel ? `${protocol}:${activeChannel.name}` : protocol,
              model: res.model,
              latencyMs: res.totalMs,
              costUsd: 0,
              fallbackUsed: false,
              isRealtime: true,
              firstAudioMs: res.firstAudioMs,
              audioDurationSec: res.audioDurationSec,
              chunkCount: res.chunkCount,
              transcript: res.transcript,
            };
          });
          void onDataChanged();
          setTimeout(() => setRtState("idle"), 1400);
        },
        onError: (msg) => {
          rtHandleRef.current = null;
          setRtStreaming(false);
          setRtProgress(null);
          setRtState("error");
          notify("error", tr("Realtime WS 实时合成失败", "Realtime WS synthesis failed"), msg);
          void onDataChanged();
          setTimeout(() => setRtState("idle"), 1600);
        },
      },
    );
  };

  const handleStopRealtime = () => {
    stopRealtimeStream();
    setRtState("idle");
  };

  const togglePlayback = () => {
    const el = audioRef.current;
    if (!el) return;
    if (el.paused) {
      void el.play();
      setPlaying(true);
    } else {
      el.pause();
      setPlaying(false);
    }
  };

  const runSttOnBlob = async (blob: Blob, filename: string) => {
    setSttState("loading");
    try {
      const res = await api.testStt(blob, filename, protocol);
      setSttResult(res);
      setSttState("success");
      await onDataChanged();
      setTimeout(() => setSttState("idle"), 1400);
    } catch (err) {
      setSttState("error");
      notify(
        "error",
        tr(`${meta.label} STT 识别失败`, `${meta.label} STT transcription failed`),
        err instanceof Error ? err.message : undefined,
      );
      setTimeout(() => setSttState("idle"), 1600);
    }
  };

  const handleRoundtripStt = async () => {
    if (!ttsResult) return;
    const filename = ttsResult.isRealtime
      ? "sandbox-realtime.wav"
      : `sandbox.${format === "opus" ? "ogg" : format}`;
    await runSttOnBlob(ttsResult.blob, filename);
  };

  const handleFileUpload = async (e: ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    await runSttOnBlob(file, file.name);
  };

  const handleMicStart = async () => {
    if (typeof navigator === "undefined" || !navigator.mediaDevices?.getUserMedia) {
      notify(
        "error",
        tr("当前浏览器上下文不支持麦克风录音", "Microphone capture is unavailable in this context"),
        tr(
          "HTTP 非本机地址可能受安全限制，可改用上方回环或上传文件测试",
          "Insecure HTTP origins may block mic access; try roundtrip STT or file upload instead",
        ),
      );
      return;
    }
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      streamRef.current = stream;
      const ctx = new AudioContext();
      audioCtxRef.current = ctx;
      const source = ctx.createMediaStreamSource(stream);
      const analyser = ctx.createAnalyser();
      analyser.fftSize = 256;
      source.connect(analyser);
      const buf = new Uint8Array(analyser.frequencyBinCount);
      const tick = () => {
        analyser.getByteTimeDomainData(buf);
        let maxDev = 0;
        for (let i = 0; i < buf.length; i++) {
          const d = Math.abs(buf[i] - 128) / 128;
          if (d > maxDev) maxDev = d;
        }
        micLevel.set(Math.min(1, maxDev * 2.4));
        rafRef.current = requestAnimationFrame(tick);
      };
      rafRef.current = requestAnimationFrame(tick);

      const rec = new MediaRecorder(stream);
      chunksRef.current = [];
      rec.ondataavailable = (ev) => {
        if (ev.data.size > 0) chunksRef.current.push(ev.data);
      };
      recorderRef.current = rec;
      rec.start();
    } catch (err) {
      stopMicHardware();
      notify(
        "error",
        tr("无法启用麦克风", "Unable to start microphone"),
        err instanceof Error ? err.message : undefined,
      );
    }
  };

  const handleMicDiscard = () => {
    if (recorderRef.current && recorderRef.current.state !== "inactive") {
      recorderRef.current.stop();
    }
    chunksRef.current = [];
    stopMicHardware();
  };

  const handleMicSend = () => {
    const rec = recorderRef.current;
    if (!rec) {
      stopMicHardware();
      return;
    }
    rec.onstop = () => {
      const mime = rec.mimeType || "audio/webm";
      const blob = new Blob(chunksRef.current, { type: mime });
      stopMicHardware();
      if (blob.size > 0) {
        const ext = mime.includes("ogg") ? "ogg" : mime.includes("mp4") ? "m4a" : "webm";
        void runSttOnBlob(blob, `mic.${ext}`);
      }
    };
    if (rec.state !== "inactive") {
      rec.stop();
    }
  };

  const showChannelSelector = enabledChannels.length > 1;

  return (
    <section
      id={`provider-sandbox-${protocol}`}
      className="rounded-[10px] border border-border bg-card p-4 space-y-4"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-sm font-semibold text-foreground">
              {meta.label} {tr("实时试听与 STT 回环测试台", "Live Preview & STT Roundtrip Sandbox")}
            </h3>
            <span className="mono text-[11px] px-1.5 py-0.5 rounded bg-muted text-muted-foreground">
              {tr(`锁定 ${meta.short}`, `Pinned ${meta.short}`)}
            </span>
          </div>
          <p className="text-xs text-muted-foreground mt-0.5">
            {tr(
              "直连当前供应商通道实测 TTS 合成与 STT 转写，复用 :8091 统一 IR 与本月计费账本",
              "Probe live TTS & STT directly on this provider using the :8091 IR pipeline and monthly ledger",
            )}
          </p>
        </div>

        <AnimatedBadge
          size="sm"
          status={enabledChannels.length > 0 ? "success" : "neutral"}
        >
          {enabledChannels.length > 0
            ? tr(`${enabledChannels.length} 条可用通道`, `${enabledChannels.length} active`)
            : tr("暂无已启用通道", "No active channels")}
        </AnimatedBadge>
      </div>

      {supportsRealtime ? (
        <div className="space-y-2">
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-border bg-background px-2.5 py-2">
            <div className="inline-flex items-center rounded-[7px] bg-muted p-0.5">
              <button
                type="button"
                onClick={() => setTtsMode("realtime")}
                className={
                  ttsMode === "realtime"
                    ? "rounded-[5px] bg-card px-2.5 py-1 text-xs font-medium text-foreground shadow-sm inline-flex items-center gap-1.5"
                    : "rounded-[5px] px-2.5 py-1 text-xs font-medium text-muted-foreground hover:text-foreground inline-flex items-center gap-1.5"
                }
              >
                <Radio className="h-3 w-3" />
                Realtime WS (/v1/realtime)
              </button>
              <button
                type="button"
                onClick={() => {
                  stopRealtimeStream();
                  setRtState("idle");
                  setTtsMode("http");
                }}
                className={
                  ttsMode === "http"
                    ? "rounded-[5px] bg-card px-2.5 py-1 text-xs font-medium text-foreground shadow-sm"
                    : "rounded-[5px] px-2.5 py-1 text-xs font-medium text-muted-foreground hover:text-foreground"
                }
              >
                {protocol === "openai"
                  ? tr("HTTP Speech (兼容中转站)", "HTTP Speech (Compat Relay)")
                  : "HTTP Speech (/v1/audio/speech)"}
              </button>
            </div>
            <span className="text-[11px] text-muted-foreground">
              {ttsMode === "realtime"
                ? tr(
                    "WebSocket 全双工流式合成 · 边收 PCM16 分片边播 · 结束后可重放 WAV 或回环 STT",
                    "Full-duplex WebSocket streaming · plays PCM16 chunks live · replay WAV or run STT after",
                  )
                : protocol === "openai"
                  ? tr(
                      "OpenAI 官方传统 TTS 已下线，仅适用于第三方兼容中转站",
                      "Official OpenAI legacy TTS is retired; HTTP mode is for compatible relays only",
                    )
                  : tr(
                      "标准 REST 语音合成 · 支持 mp3 / wav / opus 与跨通道回退",
                      "Standard REST TTS · supports mp3 / wav / opus with cross-channel fallback",
                    )}
            </span>
          </div>

          {protocol === "openai" && ttsMode === "http" ? (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-[var(--status-warn-bd)] bg-[var(--status-warn-bg)] px-3 py-2 text-xs text-[var(--status-warn-fg)]">
              <span>
                {openaiHasTtsChannel
                  ? tr(
                      "OpenAI 官方传统 /v1/audio/speech（tts-1 / tts-1-hd / gpt-4o-mini-tts）已下线，此处仅适用于配置了 TTS 能力的兼容中转站。",
                      "Official OpenAI legacy /v1/audio/speech models are retired; HTTP mode only targets TTS-enabled compatible relays.",
                    )
                  : tr(
                      "OpenAI 官方传统 TTS 已下线，当前 OpenAI 通道未启用 TTS 能力，请使用 Realtime WS (/v1/realtime)（仅兼容中转站需在通道中勾选 TTS）。",
                      "Official OpenAI legacy TTS is retired and no active OpenAI channel has TTS enabled. Use Realtime WS (/v1/realtime), or enable TTS on a compatible relay channel.",
                    )}
              </span>
              {!openaiHasTtsChannel ? (
                <button
                  type="button"
                  onClick={() => setTtsMode("realtime")}
                  className="shrink-0 rounded-[6px] border border-current/25 px-2 py-0.5 text-[11px] font-medium hover:bg-background/40 cursor-pointer"
                >
                  {tr("切回 Realtime WS", "Use Realtime WS")}
                </button>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}

      <div className="space-y-3">
        <label className="block space-y-1">
          <span className="text-xs font-medium text-muted-foreground">
            {tr("试听文本", "Sample Text")}
          </span>
          <textarea
            rows={2}
            value={sampleText}
            onChange={(e) => setSampleText(e.target.value)}
            className="w-full rounded-[8px] border border-border bg-background px-3 py-2 text-sm text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring resize-y"
            placeholder={tr("输入一段测试文本…", "Enter sample text to synthesize…")}
          />
        </label>

        <Input
          label={tr("语气 / 风格指令 (instructions，可选)", "Style / tone instructions (optional)")}
          placeholder={tr(
            "例如：温柔开心，语速稍慢，像朋友轻声聊天",
            "e.g. Warm and cheerful, slightly slower pace like chatting with a friend",
          )}
          value={instructions}
          onChange={setInstructions}
          classNames={{
            label: "text-xs font-medium text-muted-foreground mb-1",
            field: "h-8 rounded-[8px] px-3 border-border bg-background",
            input: "text-xs",
          }}
        />

        <div
          className={
            showChannelSelector
              ? "grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3"
              : "grid grid-cols-1 sm:grid-cols-3 gap-3"
          }
        >
          {ttsMode === "realtime" && supportsRealtime ? (
            <div className="space-y-1">
              <div className="text-xs font-medium text-muted-foreground">
                {tr("Realtime 模型", "Realtime Model")}
              </div>
              <Select
                value={selectedRealtimeModel}
                onValueChange={setSelectedRealtimeModel}
                sound={false}
              >
                <SelectTrigger className="h-8 rounded-[8px] px-2.5 text-xs mono">
                  <SelectValue placeholder={tr("选择 Realtime 模型", "Select Realtime model")} />
                </SelectTrigger>
                <SelectContent>
                  {realtimeModels.map((m) => (
                    <SelectItem key={m.id} value={m.id} className="text-xs mono">
                      {m.id}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          ) : protocol === "openai" && modelOptions.length === 0 ? (
            <div className="space-y-1">
              <div className="text-xs font-medium text-muted-foreground">
                {tr("中转站 TTS 模型", "Relay TTS Model")}
              </div>
              <Input
                value={selectedModel}
                onChange={setSelectedModel}
                placeholder={tr("中转站自定义模型名，如 openai/...", "Custom relay model ID")}
                classNames={{
                  field: "h-8 rounded-[8px] px-2.5 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
            </div>
          ) : (
            <div className="space-y-1">
              <div className="text-xs font-medium text-muted-foreground">
                {tr("TTS 模型", "TTS Model")}
              </div>
              <Select value={selectedModel} onValueChange={setSelectedModel} sound={false}>
                <SelectTrigger className="h-8 rounded-[8px] px-2.5 text-xs mono">
                  <SelectValue placeholder={tr("选择模型", "Select model")} />
                </SelectTrigger>
                <SelectContent>
                  {modelOptions.map((m) => (
                    <SelectItem key={m.id} value={m.id} className="text-xs mono">
                      {m.id}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          )}

          <div className="space-y-1">
            <div className="text-xs font-medium text-muted-foreground">
              {tr("指定音色", "Voice")}
            </div>
            <Select value={activeVoice} onValueChange={updateVoice} sound={false}>
              <SelectTrigger className="h-8 rounded-[8px] px-2.5 text-xs">
                <SelectValue placeholder={tr("选择音色", "Select voice")} />
              </SelectTrigger>
              <SelectContent>
                {voiceOptions.map((v) => {
                  const gender = genderLabels[v.gender] ?? "";
                  const desc = v.label && v.label !== v.id ? v.label : v.note;
                  return (
                    <SelectItem key={v.id} value={v.id} className="text-xs">
                      <span className="mono">{v.id}</span>
                      {gender ? ` · ${gender}` : ""}
                      {desc ? ` · ${desc}` : ""}
                    </SelectItem>
                  );
                })}
              </SelectContent>
            </Select>
          </div>

          <div className="space-y-1">
            <div className="text-xs font-medium text-muted-foreground">
              {tr("输出格式", "Output Format")}
            </div>
            {ttsMode === "realtime" && supportsRealtime ? (
              <div className="h-8 rounded-[8px] border border-border bg-muted/40 px-2.5 flex items-center text-xs mono text-muted-foreground">
                {tr("pcm16 · 24 kHz (实时流式)", "pcm16 · 24 kHz (live stream)")}
              </div>
            ) : (
              <Select
                value={format}
                onValueChange={(v) => setFormat(v as "mp3" | "wav" | "opus")}
                sound={false}
              >
                <SelectTrigger className="h-8 rounded-[8px] px-2.5 text-xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="mp3" className="text-xs">mp3 (audio/mpeg)</SelectItem>
                  <SelectItem value="wav" className="text-xs">wav (audio/wav)</SelectItem>
                  <SelectItem value="opus" className="text-xs">opus (ogg/opus)</SelectItem>
                </SelectContent>
              </Select>
            )}
          </div>

          {showChannelSelector ? (
            <div className="space-y-1">
              <div className="text-xs font-medium text-muted-foreground">
                {tr("指定通道", "Target Channel")}
              </div>
              <Select
                value={selectedChannelId}
                onValueChange={setSelectedChannelId}
                sound={false}
              >
                <SelectTrigger className="h-8 rounded-[8px] px-2.5 text-xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__auto__" className="text-xs">
                    {tr(
                      `按优先级自动调度 (${enabledChannels.length} 条)`,
                      `Auto by priority (${enabledChannels.length})`,
                    )}
                  </SelectItem>
                  {enabledChannels.map((ch, idx) => (
                    <SelectItem key={ch.id} value={String(ch.id)} className="text-xs">
                      #{idx + 1} {ch.name} ({ch.masked_key})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center gap-2 pt-0.5">
          {ttsMode === "realtime" && supportsRealtime ? (
            <>
              <StatefulButton
                type="button"
                size="sm"
                state={rtState}
                disabled={!sampleText.trim() || rtStreaming}
                sound={false}
                icon={<Radio className="h-3.5 w-3.5" />}
                loadingText={tr("实时播放中…", "Streaming…")}
                successText={tr("流式完成", "Done")}
                errorText={tr("连接失败", "Failed")}
                onClick={handleRealtimeSynthesize}
                className="h-8 px-3.5 rounded-[8px] text-xs font-medium"
              >
                {tr("实时流式试听", "Stream Realtime")}
              </StatefulButton>

              {rtStreaming ? (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  sound={false}
                  onClick={handleStopRealtime}
                  className="h-8 px-3 rounded-[8px] text-xs"
                >
                  <Square className="h-3 w-3" />
                  {tr("停止", "Stop")}
                </Button>
              ) : null}
            </>
          ) : (
            <StatefulButton
              type="button"
              size="sm"
              state={ttsState}
              disabled={
                !sampleText.trim() ||
                (protocol === "openai" && (!openaiHasTtsChannel || !selectedModel.trim()))
              }
              sound={false}
              icon={<Volume2 className="h-3.5 w-3.5" />}
              loadingText={tr("合成中…", "Synthesizing…")}
              successText={tr("合成完成", "Done")}
              errorText={tr("合成失败", "Failed")}
              onClick={handleSynthesize}
              className="h-8 px-3.5 rounded-[8px] text-xs font-medium"
            >
              {tr("合成并试听", "Synthesize & Play")}
            </StatefulButton>
          )}

          {ttsResult && !rtStreaming ? (
            <StatefulButton
              type="button"
              variant="outline"
              size="sm"
              state={sttState}
              sound={false}
              loadingText={tr("识别中…", "Transcribing…")}
              successText={tr("回环完成", "Done")}
              errorText={tr("识别失败", "Failed")}
              onClick={handleRoundtripStt}
              className="h-8 px-3 rounded-[8px] text-xs"
            >
              {tr("STT 回环识别", "Roundtrip STT")} ({sttModelName})
            </StatefulButton>
          ) : null}
        </div>
      </div>

      {rtProgress ? (
        <div className="rounded-[10px] border border-border bg-background p-3 space-y-1.5">
          <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
            <div className="flex items-center gap-2">
              <AnimatedBadge size="sm" status="info">
                {tr("WS 流式进行中", "WS Streaming")}
              </AnimatedBadge>
              <span className="text-foreground">
                {rtProgress.stage === "connecting"
                  ? tr("正在建立 WebSocket 握手…", "Establishing WebSocket handshake…")
                  : rtProgress.stage === "configuring"
                    ? tr(
                        "正在下发 session.update，等待首包音频…",
                        "Sending session.update, waiting for first audio delta…",
                      )
                    : tr(
                        "正在实时解码并播放 PCM16 音频分片…",
                        "Decoding & playing PCM16 audio chunks live…",
                      )}
              </span>
            </div>
            <div className="flex items-center gap-3 mono tabular text-muted-foreground">
              {rtProgress.firstAudioMs !== null ? (
                <span>
                  {tr(`首包 ${rtProgress.firstAudioMs} ms`, `TTFA ${rtProgress.firstAudioMs} ms`)}
                </span>
              ) : null}
              <span>{tr(`分片 ${rtProgress.chunkCount}`, `Chunks ${rtProgress.chunkCount}`)}</span>
              <span>
                {tr(
                  `时长 ${rtProgress.audioDurationSec.toFixed(1)}s`,
                  `Duration ${rtProgress.audioDurationSec.toFixed(1)}s`,
                )}
              </span>
            </div>
          </div>
          {rtProgress.transcript ? (
            <p className="text-xs text-muted-foreground leading-relaxed">
              {rtProgress.transcript}
            </p>
          ) : null}
        </div>
      ) : null}

      {ttsResult ? (
        <div className="rounded-[10px] border border-border bg-background p-3 space-y-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <AnimatedBadge
                size="sm"
                status={ttsResult.fallbackUsed ? "warning" : "success"}
              >
                {ttsResult.provider}
              </AnimatedBadge>
              <span className="mono text-xs text-foreground">{ttsResult.model}</span>
              {ttsResult.isRealtime ? (
                <span className="mono text-[10px] px-1.5 py-0.5 rounded border border-border text-muted-foreground">
                  WS · WAV 24kHz
                </span>
              ) : null}
            </div>
            <div className="flex items-center gap-3 mono tabular text-xs text-muted-foreground">
              {ttsResult.firstAudioMs != null ? (
                <span>
                  {tr(`首包 ${ttsResult.firstAudioMs} ms`, `TTFA ${ttsResult.firstAudioMs} ms`)}
                </span>
              ) : null}
              {ttsResult.audioDurationSec != null ? (
                <span>{ttsResult.audioDurationSec.toFixed(1)}s</span>
              ) : null}
              <span>{ttsResult.latencyMs} ms</span>
              {!ttsResult.isRealtime ? (
                <span>{formatUsd(ttsResult.costUsd, 6)}</span>
              ) : null}
            </div>
          </div>
          {ttsResult.transcript ? (
            <p className="text-xs text-muted-foreground leading-relaxed">
              {tr("字幕：", "Transcript: ")}
              {ttsResult.transcript}
            </p>
          ) : null}

          <div className="flex items-center gap-3">
            <Button
              type="button"
              variant="outline"
              size="icon"
              sound={false}
              aria-label={playing ? tr("暂停试听", "Pause playback") : tr("播放试听", "Play audio")}
              onClick={togglePlayback}
              className="h-8 w-8 rounded-full shrink-0"
            >
              {playing ? <Square className="h-3 w-3" /> : <Play className="h-3.5 w-3.5" />}
            </Button>
            <audio
              ref={audioRef}
              src={ttsResult.url}
              controls
              onPlay={() => setPlaying(true)}
              onPause={() => setPlaying(false)}
              onEnded={() => setPlaying(false)}
              className="w-full h-8"
            />
          </div>
        </div>
      ) : null}

      <div className="rounded-[10px] border border-border bg-background p-3 space-y-2.5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            <Mic className="h-3.5 w-3.5 text-foreground shrink-0" />
            <span>
              {tr("STT 实时校验", "Live STT Check")}（
              <span className="mono text-foreground">{sttModelName}</span> ·{" "}
              {tr("麦克风或上传音频", "Microphone or audio file")}）
            </span>
          </div>

          <div className="flex flex-wrap sm:flex-nowrap items-center gap-2 shrink-0">
            <VoiceNote
              level={micLevel}
              onRecordStart={handleMicStart}
              onDiscard={handleMicDiscard}
              onSend={handleMicSend}
              maxDuration={45}
              labels={{
                record: tr("录音识别", "Record STT"),
                send: tr("发送识别", "Transcribe"),
                discard: tr("取消录音", "Cancel"),
                recording: tr("正在录音", "Recording"),
                sent: tr("已发送", "Sent"),
              }}
            />

            <input
              ref={fileInputRef}
              type="file"
              accept="audio/*"
              onChange={handleFileUpload}
              className="hidden"
            />
            <Button
              type="button"
              variant="outline"
              size="sm"
              sound={false}
              onClick={() => fileInputRef.current?.click()}
              className="h-8 px-3 rounded-[8px] text-xs whitespace-nowrap shrink-0"
            >
              <Upload className="h-3.5 w-3.5 shrink-0" />
              <span>{tr("上传音频", "Upload Audio")}</span>
            </Button>
          </div>
        </div>

        {sttResult ? (
          <div className="rounded-[8px] border border-border bg-card p-3 space-y-1.5">
            <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
              <div className="flex items-center gap-2">
                <AnimatedBadge
                  size="sm"
                  status={sttResult.fallback_used ? "warning" : "success"}
                >
                  {sttResult.provider}
                </AnimatedBadge>
                <span className="mono text-muted-foreground">{sttResult.model}</span>
              </div>
              <div className="mono tabular text-muted-foreground">
                {sttResult.latency_ms} ms · {formatUsd(sttResult.cost_usd, 6)}
              </div>
            </div>
            <p className="text-sm text-foreground leading-relaxed">{sttResult.text}</p>
          </div>
        ) : null}
      </div>
    </section>
  );
}
