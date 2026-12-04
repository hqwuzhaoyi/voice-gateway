export type TabId = "overview" | "providers" | "routing" | "logs";

export const NAV_ITEMS: { id: TabId; label: string; shortLabel: string; hint: string }[] = [
  { id: "overview", label: "总览", shortLabel: "总览", hint: "G O" },
  { id: "providers", label: "通道与额度", shortLabel: "通道", hint: "G P" },
  { id: "routing", label: "路由与试听", shortLabel: "路由", hint: "G R" },
  { id: "logs", label: "调用流水", shortLabel: "流水", hint: "G L" },
];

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
  { value: "nova", note: "明快清晰" },
  { value: "shimmer", note: "柔和细腻" },
  { value: "sage", note: "沉稳知性" },
  { value: "marin", note: "自然对话" },
  { value: "alloy", note: "中性均衡" },
];

export const PROVIDER_META: Record<
  "gemini" | "minimax" | "openai",
  { label: string; desc: string }
> = {
  gemini: {
    label: "Gemini 池",
    desc: "多 Key 月度限额池（Vertex/AI Studio）",
  },
  minimax: {
    label: "MiniMax",
    desc: "T2A v2 / ASR 兜底与中文直连",
  },
  openai: {
    label: "OpenAI 池",
    desc: "官方或 NewAPI 兼容音频接口多 Key 池",
  },
};

export function formatUsd(v: number, digits = 2): string {
  if (!Number.isFinite(v)) return "$0.00";
  if (v > 0 && v < 0.01 && digits === 2) {
    return `$${v.toFixed(4)}`;
  }
  return `$${v.toFixed(digits)}`;
}

export function formatUptime(secs: number): string {
  if (!Number.isFinite(secs) || secs <= 0) return "刚刚启动";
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
