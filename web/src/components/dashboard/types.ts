import type { AppLocale } from "@/lib/app-i18n";

export type TabId = "overview" | "providers" | "routing" | "gateway" | "logs";

export type ProtocolKind = "gemini" | "openai" | "minimax" | "xiaomi_mimo";

const DEPRECATED_OPENAI_TTS_MODELS = new Set(["tts-1", "tts-1-hd", "gpt-4o-mini-tts"]);

export function isDeprecatedOpenAiTtsModel(model?: string | null): boolean {
  const lower = (model ?? "").trim().toLowerCase();
  if (!lower) return false;
  return DEPRECATED_OPENAI_TTS_MODELS.has(lower) || lower.startsWith("gpt-4o-mini-tts-");
}

export interface NavItemDef {
  id: TabId;
  label: string;
  shortLabel: string;
  hint: string;
}

export function getNavItems(lang: AppLocale): NavItemDef[] {
  if (lang === "en") {
    return [
      { id: "overview", label: "Overview", shortLabel: "Overview", hint: "G O" },
      { id: "providers", label: "Providers", shortLabel: "Providers", hint: "G P" },
      { id: "routing", label: "Router", shortLabel: "Router", hint: "G R" },
      { id: "gateway", label: "Gateway", shortLabel: "Gateway", hint: "G G" },
      { id: "logs", label: "Logs", shortLabel: "Logs", hint: "G L" },
    ];
  }
  return [
    { id: "overview", label: "总览", shortLabel: "总览", hint: "G O" },
    { id: "providers", label: "供应商 Provider", shortLabel: "供应商", hint: "G P" },
    { id: "routing", label: "路由 Router", shortLabel: "路由", hint: "G R" },
    { id: "gateway", label: "网关", shortLabel: "网关", hint: "G G" },
    { id: "logs", label: "调用流水", shortLabel: "流水", hint: "G L" },
  ];
}

export const NAV_ITEMS: NavItemDef[] = getNavItems("zh");

export const GEMINI_FEMALE_VOICES: { value: string; note: string }[] = [
  { value: "Aoede", note: "推荐 · 清晰自然" },
  { value: "Kore", note: "温和知性" },
  { value: "Leda", note: "轻快年轻" },
  { value: "Zephyr", note: "明快通透" },
  { value: "Callirrhoe", note: "柔和抒情" },
  { value: "Autonoe", note: "稳重播报" },
  { value: "Despina", note: "温暖叙事" },
  { value: "Erinome", note: "冷静专业" },
  { value: "Laomedeia", note: "活力对话" },
  { value: "Achernar", note: "温和舒缓" },
  { value: "Sulafat", note: "温柔质感" },
];

export const OPENAI_FEMALE_VOICES: { value: string; note: string }[] = [
  { value: "coral", note: "推荐 · 温暖自然" },
  { value: "marin", note: "推荐 · 自然对话（新版首选）" },
  { value: "nova", note: "明快清晰" },
  { value: "shimmer", note: "柔和细腻" },
  { value: "sage", note: "沉稳知性" },
  { value: "alloy", note: "中性均衡" },
];

export const XIAOMI_MIMO_VOICES: { value: string; note: string }[] = [
  { value: "冰糖", note: "推荐 · 清甜自然女声" },
  { value: "茉莉", note: "柔和抒情女声" },
  { value: "苏打", note: "活力轻快女声" },
  { value: "白桦", note: "温和知性" },
  { value: "Mia", note: "英文女声自然" },
  { value: "Chloe", note: "英文女声明快" },
  { value: "mimo_default", note: "官方默认" },
];

export interface ProviderMetaItem {
  label: string;
  short: string;
  desc: string;
  defaultBase: string;
  defaultTts: string;
  defaultStt: string;
  defaultVoice: string;
}

export function getProviderMeta(lang: AppLocale): Record<ProtocolKind, ProviderMetaItem> {
  if (lang === "en") {
    return {
      gemini: {
        label: "Gemini Pool",
        short: "GEM",
        desc: "Multi-key monthly quota pool (Vertex / AI Studio native & compat)",
        defaultBase: "https://generativelanguage.googleapis.com",
        defaultTts: "gemini-3.8-flash-tts",
        defaultStt: "gemini-3.8-flash",
        defaultVoice: "Aoede",
      },
      minimax: {
        label: "MiniMax",
        short: "MM",
        desc: "T2A v2 / ASR fallback & low-latency Chinese speech",
        defaultBase: "https://api.minimaxi.com",
        defaultTts: "speech-2.8-turbo",
        defaultStt: "asr-1.0",
        defaultVoice: "female-shaonv",
      },
      openai: {
        label: "OpenAI Pool",
        short: "OAI",
        desc: "STT (gpt-transcribe) + Realtime WS (/v1/realtime); legacy HTTP TTS retired (compat relays optional)",
        defaultBase: "https://api.openai.com/v1",
        defaultTts: "",
        defaultStt: "gpt-transcribe",
        defaultVoice: "coral",
      },
      xiaomi_mimo: {
        label: "Xiaomi MiMo",
        short: "MiMo",
        desc: "MiMo v2.5 TTS (Sync/SSE) & v2.6 Multimodal STT",
        defaultBase: "https://api.xiaomimimo.com/v1",
        defaultTts: "mimo-v2.5-tts",
        defaultStt: "mimo-v2.6-pro",
        defaultVoice: "冰糖",
      },
    };
  }
  return {
    gemini: {
      label: "Gemini 池",
      short: "GEM",
      desc: "多 Key 月度限额池（Vertex / AI Studio 原生与兼容）",
      defaultBase: "https://generativelanguage.googleapis.com",
      defaultTts: "gemini-3.8-flash-tts",
      defaultStt: "gemini-3.8-flash",
      defaultVoice: "Aoede",
    },
    minimax: {
      label: "MiniMax",
      short: "MM",
      desc: "T2A v2 / ASR 兜底与中文高速直连",
      defaultBase: "https://api.minimaxi.com",
      defaultTts: "speech-2.8-turbo",
      defaultStt: "asr-1.0",
      defaultVoice: "female-shaonv",
    },
    openai: {
      label: "OpenAI 池",
      short: "OAI",
      desc: "STT (gpt-transcribe) + Realtime WS (/v1/realtime)；官方传统 TTS 已下线（兼容中转站可选）",
      defaultBase: "https://api.openai.com/v1",
      defaultTts: "",
      defaultStt: "gpt-transcribe",
      defaultVoice: "coral",
    },
    xiaomi_mimo: {
      label: "小米 MiMo",
      short: "MiMo",
      desc: "MiMo v2.5 语音合成（同步/SSE）/ v2.6 音频理解",
      defaultBase: "https://api.xiaomimimo.com/v1",
      defaultTts: "mimo-v2.5-tts",
      defaultStt: "mimo-v2.6-pro",
      defaultVoice: "冰糖",
    },
  };
}

export const PROVIDER_META: Record<ProtocolKind, ProviderMetaItem> = getProviderMeta("zh");

export function formatUsd(v: number, digits = 2): string {
  if (!Number.isFinite(v)) return "$0.00";
  if (v > 0 && v < 0.01 && digits === 2) {
    return `$${v.toFixed(4)}`;
  }
  return `$${v.toFixed(digits)}`;
}

export function formatUptime(secs: number, lang: AppLocale = "zh"): string {
  if (!Number.isFinite(secs) || secs <= 0) {
    return lang === "en" ? "Just started" : "刚刚启动";
  }
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m ${secs % 60}s`;
}

export function formatTs(unixSecs: number): string {
  if (!unixSecs) return "-";
  const d = new Date(unixSecs * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}
