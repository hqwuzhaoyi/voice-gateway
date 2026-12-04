"use client";

import { Mic, Play, Plus, Square, Trash2, Upload, Volume2 } from "lucide-react";
import { useMotionValue } from "motion/react";
import { useEffect, useRef, useState, type ChangeEvent, type FormEvent } from "react";
import { VoiceNote } from "@/components/agents/voice-note";
import { AnimatedBadge } from "@/components/motion/animated-badge";
import { Button } from "@/components/motion/button/base";
import { StatefulButton, type ButtonState } from "@/components/motion/button/stateful";
import { CopyButton } from "@/components/motion/copy-button";
import { Input } from "@/components/motion/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/motion/select";
import {
  SortableList,
  SortableListGroup,
  SortableListHandle,
  SortableListItem,
  SortableListItemContent,
  SortableListUndo,
} from "@/components/motion/sortable-stack";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/motion/tabs";
import {
  api,
  type AdminSettings,
  type ModelAliasItem,
  type TestSttResult,
  type TestTtsResult,
} from "@/lib/api";
import {
  GEMINI_FEMALE_VOICES,
  OPENAI_FEMALE_VOICES,
  PROVIDER_META,
  XIAOMI_MIMO_VOICES,
  type ProtocolKind,
  formatUsd,
} from "../types";

interface RoutingViewProps {
  settings: AdminSettings;
  aliases: ModelAliasItem[];
  onDataChanged: () => Promise<void>;
  notify: (status: "success" | "error" | "info", title: string, description?: string) => void;
}

type SortableProviderItem = { id: ProtocolKind; label: string; desc: string };

const CANONICAL_PROTOCOLS: ProtocolKind[] = [
  "gemini",
  "minimax",
  "openai",
  "xiaomi_mimo",
];

function buildSortableProviders(order: string[]): SortableProviderItem[] {
  const normalized: ProtocolKind[] = [];
  for (const item of order) {
    if (
      CANONICAL_PROTOCOLS.includes(item as ProtocolKind) &&
      !normalized.includes(item as ProtocolKind)
    ) {
      normalized.push(item as ProtocolKind);
    }
  }
  for (const p of CANONICAL_PROTOCOLS) {
    if (!normalized.includes(p)) normalized.push(p);
  }
  return normalized.map((id) => ({
    id,
    label: PROVIDER_META[id].label,
    desc: PROVIDER_META[id].desc,
  }));
}

export function RoutingView({
  settings,
  aliases,
  onDataChanged,
  notify,
}: RoutingViewProps) {
  // Channel routing order & model defaults
  const [routingItems, setRoutingItems] = useState<SortableProviderItem[]>(() =>
    buildSortableProviders(settings.routing_order),
  );
  const [ttsModel, setTtsModel] = useState(settings.gemini_tts_model);
  const [sttModel, setSttModel] = useState(settings.gemini_stt_model);
  const [defaultVoice, setDefaultVoice] = useState(settings.gemini_default_voice);
  const [oaiTtsModel, setOaiTtsModel] = useState(settings.openai_tts_model);
  const [oaiSttModel, setOaiSttModel] = useState(settings.openai_stt_model);
  const [oaiVoice, setOaiVoice] = useState(settings.openai_default_voice);
  const [mimoTtsModel, setMimoTtsModel] = useState(settings.xiaomi_mimo_tts_model);
  const [mimoSttModel, setMimoSttModel] = useState(settings.xiaomi_mimo_stt_model);
  const [mimoVoice, setMimoVoice] = useState(settings.xiaomi_mimo_default_voice);
  const [saveState, setSaveState] = useState<ButtonState>("idle");

  // Model Aliases CRUD
  const [aliasName, setAliasName] = useState("");
  const [aliasProtocol, setAliasProtocol] = useState<ProtocolKind>("xiaomi_mimo");
  const [aliasTargetModel, setAliasTargetModel] = useState("mimo-v2.5-tts");
  const [aliasTargetVoice, setAliasTargetVoice] = useState("");
  const [aliasSaveState, setAliasSaveState] = useState<ButtonState>("idle");

  // TTS sandbox state
  const [sampleText, setSampleText] = useState(
    "你好，这是来自 voice-gateway 管理台的实时语音合成与回环测试。",
  );
  const [channelMode, setChannelMode] = useState<"auto" | ProtocolKind>("auto");
  const [testVoice, setTestVoice] = useState(settings.gemini_default_voice);
  const [testFormat, setTestFormat] = useState<"mp3" | "wav" | "opus">("mp3");
  const [instructions, setInstructions] = useState("");
  const [ttsState, setTtsState] = useState<ButtonState>("idle");
  const [ttsResult, setTtsResult] = useState<TestTtsResult | null>(null);
  const [playing, setPlaying] = useState(false);
  const audioRef = useRef<HTMLAudioElement | null>(null);

  // STT sandbox & VoiceNote mic recorder
  const [sttState, setSttState] = useState<ButtonState>("idle");
  const [sttResult, setSttResult] = useState<TestSttResult | null>(null);
  const micLevel = useMotionValue(0);
  const recorderRef = useRef<MediaRecorder | null>(null);
  const chunksRef = useRef<Blob[]>([]);
  const streamRef = useRef<MediaStream | null>(null);
  const rafRef = useRef<number | null>(null);
  const audioCtxRef = useRef<AudioContext | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [originHost, setOriginHost] = useState("192.168.2.27");

  useEffect(() => {
    setRoutingItems(buildSortableProviders(settings.routing_order));
    setTtsModel(settings.gemini_tts_model);
    setSttModel(settings.gemini_stt_model);
    setDefaultVoice(settings.gemini_default_voice);
    setOaiTtsModel(settings.openai_tts_model);
    setOaiSttModel(settings.openai_stt_model);
    setOaiVoice(settings.openai_default_voice);
    setMimoTtsModel(settings.xiaomi_mimo_tts_model);
    setMimoSttModel(settings.xiaomi_mimo_stt_model);
    setMimoVoice(settings.xiaomi_mimo_default_voice);
    setTestVoice(
      channelMode === "openai"
        ? settings.openai_default_voice
        : channelMode === "xiaomi_mimo"
          ? settings.xiaomi_mimo_default_voice
          : settings.gemini_default_voice,
    );
  }, [settings, channelMode]);

  useEffect(() => {
    if (typeof window !== "undefined" && window.location.hostname) {
      setOriginHost(window.location.hostname);
    }
    return () => {
      stopMicHardware();
    };
  }, []);

  useEffect(() => {
    return () => {
      if (ttsResult?.url) URL.revokeObjectURL(ttsResult.url);
    };
  }, [ttsResult]);

  function stopMicHardware() {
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
  }

  const handleReorderProviders = async (next: SortableProviderItem[]) => {
    setRoutingItems(next);
    try {
      await api.updateSettings({
        routing_order: next.map((item) => item.id),
      });
      notify(
        "success",
        "通道优先级已热更新",
        next.map((item) => item.label).join(" → "),
      );
      await onDataChanged();
    } catch (err) {
      notify("error", "路由顺序更新失败", err instanceof Error ? err.message : undefined);
      await onDataChanged();
    }
  };

  const handleSaveRouting = async (e: FormEvent) => {
    e.preventDefault();
    setSaveState("loading");
    try {
      await api.updateSettings({
        gemini_tts_model: ttsModel,
        gemini_stt_model: sttModel,
        gemini_default_voice: defaultVoice,
        openai_tts_model: oaiTtsModel,
        openai_stt_model: oaiSttModel,
        openai_default_voice: oaiVoice,
        xiaomi_mimo_tts_model: mimoTtsModel,
        xiaomi_mimo_stt_model: mimoSttModel,
        xiaomi_mimo_default_voice: mimoVoice,
      });
      setSaveState("success");
      notify("success", "默认路由策略已热更新");
      await onDataChanged();
      setTimeout(() => setSaveState("idle"), 1500);
    } catch (err) {
      setSaveState("error");
      notify("error", "保存失败", err instanceof Error ? err.message : undefined);
      setTimeout(() => setSaveState("idle"), 1600);
    }
  };

  const handleAliasProtocolChange = (nextStr: string) => {
    const nextProto = nextStr as ProtocolKind;
    setAliasProtocol(nextProto);
    setAliasTargetModel(PROVIDER_META[nextProto].defaultTts);
  };

  const handleUpsertAlias = async (e: FormEvent) => {
    e.preventDefault();
    if (!aliasName.trim() || !aliasTargetModel.trim()) {
      notify("error", "请填写客户端别名与目标上游模型");
      return;
    }
    setAliasSaveState("loading");
    try {
      await api.upsertAlias({
        alias: aliasName.trim(),
        target_protocol: aliasProtocol,
        target_model: aliasTargetModel.trim(),
        target_voice: aliasTargetVoice.trim() || undefined,
        enabled: true,
      });
      setAliasName("");
      setAliasTargetVoice("");
      setAliasSaveState("success");
      notify("success", "模型别名映射已保存");
      await onDataChanged();
      setTimeout(() => setAliasSaveState("idle"), 1200);
    } catch (err) {
      setAliasSaveState("error");
      notify("error", "保存别名失败", err instanceof Error ? err.message : undefined);
      setTimeout(() => setAliasSaveState("idle"), 1500);
    }
  };

  const handleDeleteAlias = async (alias: string) => {
    try {
      await api.deleteAlias(alias);
      notify("success", `已删除别名「${alias}」`);
      await onDataChanged();
    } catch (err) {
      notify("error", "删除别名失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleSynthesize = async () => {
    if (!sampleText.trim()) return;
    setTtsState("loading");
    setSttResult(null);
    setPlaying(false);
    try {
      const res = await api.testTts({
        input: sampleText,
        voice: testVoice,
        response_format: testFormat,
        instructions: instructions.trim() || undefined,
        force_provider: channelMode === "auto" ? undefined : channelMode,
      });
      setTtsResult((prev) => {
        if (prev?.url) URL.revokeObjectURL(prev.url);
        return res;
      });
      setTtsState("success");
      await onDataChanged();
      setTimeout(() => setTtsState("idle"), 1500);
    } catch (err) {
      setTtsState("error");
      notify("error", "TTS 合成失败", err instanceof Error ? err.message : undefined);
      setTimeout(() => setTtsState("idle"), 1600);
    }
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
      const res = await api.testStt(
        blob,
        filename,
        channelMode === "auto" ? undefined : channelMode,
      );
      setSttResult(res);
      setSttState("success");
      await onDataChanged();
      setTimeout(() => setSttState("idle"), 1500);
    } catch (err) {
      setSttState("error");
      notify("error", "STT 识别失败", err instanceof Error ? err.message : undefined);
      setTimeout(() => setSttState("idle"), 1600);
    }
  };

  const handleRoundtripStt = async () => {
    if (!ttsResult) return;
    await runSttOnBlob(ttsResult.blob, `sandbox.${testFormat === "opus" ? "ogg" : testFormat}`);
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
        "当前浏览器上下文不支持麦克风录音",
        "HTTP 非本机地址可能受安全限制，可改用上方回环或上传文件测试",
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
      notify("error", "无法启用麦克风", err instanceof Error ? err.message : undefined);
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

  const sandboxVoices =
    channelMode === "openai"
      ? OPENAI_FEMALE_VOICES
      : channelMode === "xiaomi_mimo"
        ? XIAOMI_MIMO_VOICES
        : GEMINI_FEMALE_VOICES;

  const curlOpenAiTts = `curl -sS -X POST http://${originHost}:8091/v1/audio/speech \\
  -H "Content-Type: application/json" \\
  -d '{"model":"gpt-4o-mini-tts","voice":"${oaiVoice}","instructions":"温柔自然","input":"你好，世界","response_format":"mp3"}' \\
  --output speech.mp3`;

  const curlOpenAiSse = `curl -N -X POST http://${originHost}:8091/v1/audio/speech \\
  -H "Content-Type: application/json" \\
  -d '{"model":"tts-1","voice":"${defaultVoice}","input":"实时 SSE 流式合成测试","response_format":"mp3","stream_format":"sse"}'`;

  const curlGeminiTts = `curl -sS -X POST http://${originHost}:8091/v1beta/models/gemini-2.5-flash-preview-tts:generateContent \\
  -H "Content-Type: application/json" \\
  -d '{"contents":[{"parts":[{"text":"你好，Gemini 原生协议接入网关"}]}],"generationConfig":{"speechConfig":{"voiceConfig":{"prebuiltVoiceConfig":{"voiceName":"${defaultVoice}"}}}}}'`;

  const curlGeminiStream = `curl -N -X POST http://${originHost}:8091/v1beta/models/gemini-2.5-flash-preview-tts:streamGenerateContent?alt=sse \\
  -H "Content-Type: application/json" \\
  -d '{"contents":[{"parts":[{"text":"你好，Gemini 流式直转其它上游"}]}]}'`;

  const curlMinimaxTts = `curl -sS -X POST http://${originHost}:8091/v1/t2a_v2 \\
  -H "Content-Type: application/json" \\
  -d '{"model":"speech-2.8-turbo","text":"你好，MiniMax 原生协议接入","voice_setting":{"voice_id":"female-shaonv"},"audio_setting":{"format":"mp3"}}'`;

  const curlStt = `curl -sS -X POST http://${originHost}:8091/v1/audio/transcriptions \\
  -F "file=@speech.mp3" \\
  -F "model=whisper-1"`;

  const curlMimoSse = `curl -N -X POST http://${originHost}:8091/v1/chat/completions \\
  -H "Content-Type: application/json" \\
  -d '{"model":"mimo-v2.5-tts","stream":true,"audio":{"format":"mp3","voice":"${mimoVoice}"},"messages":[{"role":"assistant","content":"你好，这是小米 MiMo SSE 流式语音合成"}]}'`;

  return (
    <div className="space-y-5">
      <div className="grid grid-cols-1 lg:grid-cols-3 gap-4">
        {/* Left Column: Channel Priority Chain + Model Aliases + Model Defaults */}
        <div className="space-y-4">
          <section className="rounded-[10px] border border-border bg-card p-4 space-y-3">
            <div>
              <h2 className="text-sm font-semibold text-foreground">默认通道优先级链</h2>
              <p className="text-xs text-muted-foreground">
                客户端传标准 <code className="mono">tts-1 / whisper-1</code> 时按此顺序路由与自动降级
              </p>
            </div>

            <SortableList
              items={routingItems}
              onItemsChange={(next) => void handleReorderProviders(next)}
              getItemLabel={(item) => item.label}
              label="默认通道路由优先级"
              labels={{
                reorder: "拖动或用上下方向键调整 {item} 优先级",
                undo: "撤销顺序",
              }}
              className="max-w-none space-y-2"
            >
              {(items) => (
                <>
                  <SortableListGroup aria-label="默认通道路由优先级">
                    {items.map((item, idx) => (
                      <SortableListItem
                        key={item.id}
                        id={item.id}
                        className="rounded-[8px] border border-border bg-background p-2.5 gap-2"
                      >
                        <SortableListHandle className="h-7 w-7 rounded-[6px]" />
                        <SortableListItemContent className="min-w-0">
                          <div className="flex items-center gap-2">
                            <span className="mono text-[11px] px-1.5 py-0.5 rounded bg-muted text-foreground">
                              {idx + 1}
                            </span>
                            <span className="text-xs font-medium text-foreground">
                              {item.label}
                            </span>
                          </div>
                          <p className="text-[11px] text-muted-foreground truncate mt-0.5">
                            {item.desc}
                          </p>
                        </SortableListItemContent>
                      </SortableListItem>
                    ))}
                  </SortableListGroup>
                  <SortableListUndo />
                </>
              )}
            </SortableList>
          </section>

          {/* Model Aliases CRUD */}
          <section className="rounded-[10px] border border-border bg-card p-4 space-y-3">
            <div>
              <h2 className="text-sm font-semibold text-foreground">模型别名映射 (Model Aliases)</h2>
              <p className="text-xs text-muted-foreground">
                将客户端传入的自定义模型名精确映射到任意上游协议、模型与音色
              </p>
            </div>

            {aliases.length === 0 ? (
              <div className="rounded-[8px] border border-dashed border-border py-3 text-center text-xs text-muted-foreground">
                暂无别名规则，例如可将 <code className="mono">tts-hd-cn</code> 映射到 MiMo
              </div>
            ) : (
              <div className="space-y-1.5">
                {aliases.map((a) => (
                  <div
                    key={a.alias}
                    className="flex items-center justify-between gap-2 rounded-[8px] border border-border bg-background px-2.5 py-2 text-xs"
                  >
                    <div className="min-w-0">
                      <div className="flex items-center gap-1.5 flex-wrap">
                        <span className="mono font-medium text-foreground">{a.alias}</span>
                        <span className="text-muted-foreground">→</span>
                        <span className="mono text-[10px] px-1 py-0.5 rounded bg-muted text-foreground">
                          {PROVIDER_META[a.target_protocol]?.short ?? a.target_protocol}
                        </span>
                        <span className="mono text-muted-foreground truncate">
                          {a.target_model}
                          {a.target_voice ? ` · ${a.target_voice}` : ""}
                        </span>
                      </div>
                    </div>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon"
                      sound={false}
                      aria-label={`删除别名 ${a.alias}`}
                      onClick={() => void handleDeleteAlias(a.alias)}
                      className="h-7 w-7 rounded-[6px] text-muted-foreground hover:text-destructive shrink-0"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </Button>
                  </div>
                ))}
              </div>
            )}

            <form onSubmit={handleUpsertAlias} className="space-y-2 pt-2 border-t border-border">
              <div className="grid grid-cols-2 gap-2">
                <Input
                  label="客户端模型名"
                  placeholder="tts-hd-cn"
                  value={aliasName}
                  onChange={setAliasName}
                  classNames={{
                    label: "text-[11px] text-muted-foreground mb-1",
                    field: "h-8 rounded-[7px] px-2.5 border-border bg-background",
                    input: "text-xs mono",
                  }}
                />
                <div className="space-y-1">
                  <label className="block text-[11px] text-muted-foreground">目标协议</label>
                  <Select
                    value={aliasProtocol}
                    onValueChange={handleAliasProtocolChange}
                    sound={false}
                  >
                    <SelectTrigger className="h-8 rounded-[7px] px-2.5 text-xs">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {CANONICAL_PROTOCOLS.map((p) => (
                        <SelectItem key={p} value={p} className="text-xs">
                          {PROVIDER_META[p].label}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
              </div>
              <div className="grid grid-cols-2 gap-2">
                <Input
                  label="上游模型"
                  placeholder="mimo-v2.5-tts"
                  value={aliasTargetModel}
                  onChange={setAliasTargetModel}
                  classNames={{
                    label: "text-[11px] text-muted-foreground mb-1",
                    field: "h-8 rounded-[7px] px-2.5 border-border bg-background",
                    input: "text-xs mono",
                  }}
                />
                <Input
                  label="默认音色（可选）"
                  placeholder="冰糖 / coral"
                  value={aliasTargetVoice}
                  onChange={setAliasTargetVoice}
                  classNames={{
                    label: "text-[11px] text-muted-foreground mb-1",
                    field: "h-8 rounded-[7px] px-2.5 border-border bg-background",
                    input: "text-xs mono",
                  }}
                />
              </div>
              <StatefulButton
                type="submit"
                variant="outline"
                size="sm"
                state={aliasSaveState}
                sound={false}
                icon={<Plus className="h-3.5 w-3.5" />}
                loadingText="保存中…"
                successText="已添加"
                errorText="失败"
                className="w-full h-8 rounded-[8px] text-xs"
              >
                添加 / 更新模型别名
              </StatefulButton>
            </form>
          </section>

          {/* Default Models & Voices */}
          <form
            onSubmit={handleSaveRouting}
            className="rounded-[10px] border border-border bg-card p-4 space-y-3.5"
          >
            <div>
              <h2 className="text-sm font-semibold text-foreground">默认模型与女声音色</h2>
              <p className="text-xs text-muted-foreground">
                保存后实时热生效，无需重启容器或网关进程
              </p>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-1 gap-2.5">
              <Input
                label="Gemini 默认 TTS 模型"
                value={ttsModel}
                onChange={setTtsModel}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-8 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              <Input
                label="Gemini 默认 STT 模型"
                value={sttModel}
                onChange={setSttModel}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-8 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              <div className="space-y-1">
                <div className="text-xs font-medium text-muted-foreground">
                  Gemini 默认女声音色
                </div>
                <Select value={defaultVoice} onValueChange={setDefaultVoice} sound={false}>
                  <SelectTrigger className="h-8 rounded-[8px] px-3 text-xs">
                    <SelectValue placeholder="选择音色" />
                  </SelectTrigger>
                  <SelectContent>
                    {GEMINI_FEMALE_VOICES.map((v) => (
                      <SelectItem key={v.value} value={v.value}>
                        <span className="font-medium">{v.value}</span>
                        <span className="text-xs text-muted-foreground ml-1.5">
                          {v.note}
                        </span>
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>

              <Input
                label="OpenAI 默认 TTS 模型"
                value={oaiTtsModel}
                onChange={setOaiTtsModel}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-8 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              <Input
                label="OpenAI 默认 STT 模型"
                value={oaiSttModel}
                onChange={setOaiSttModel}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-8 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              <div className="space-y-1">
                <div className="text-xs font-medium text-muted-foreground">
                  OpenAI 默认女声音色
                </div>
                <Select value={oaiVoice} onValueChange={setOaiVoice} sound={false}>
                  <SelectTrigger className="h-8 rounded-[8px] px-3 text-xs">
                    <SelectValue placeholder="选择音色" />
                  </SelectTrigger>
                  <SelectContent>
                    {OPENAI_FEMALE_VOICES.map((v) => (
                      <SelectItem key={v.value} value={v.value}>
                        <span className="font-medium">{v.value}</span>
                        <span className="text-xs text-muted-foreground ml-1.5">
                          {v.note}
                        </span>
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>

              <Input
                label="小米 MiMo 默认 TTS 模型"
                value={mimoTtsModel}
                onChange={setMimoTtsModel}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-8 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              <Input
                label="小米 MiMo 默认 STT 模型"
                value={mimoSttModel}
                onChange={setMimoSttModel}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-8 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              <div className="space-y-1">
                <div className="text-xs font-medium text-muted-foreground">
                  小米 MiMo 默认女声音色
                </div>
                <Select value={mimoVoice} onValueChange={setMimoVoice} sound={false}>
                  <SelectTrigger className="h-8 rounded-[8px] px-3 text-xs">
                    <SelectValue placeholder="选择音色" />
                  </SelectTrigger>
                  <SelectContent>
                    {XIAOMI_MIMO_VOICES.map((v) => (
                      <SelectItem key={v.value} value={v.value}>
                        <span className="font-medium">{v.value}</span>
                        <span className="text-xs text-muted-foreground ml-1.5">
                          {v.note}
                        </span>
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            </div>

            <div className="rounded-[8px] border border-border bg-background p-3 text-xs space-y-1.5">
              <div className="font-medium text-foreground">模型强制分流规则</div>
              <ul className="text-muted-foreground space-y-1 list-disc pl-4">
                <li>
                  <code className="mono">mimo-*</code> / <code className="mono">xiaomi/*</code> → 直连小米 MiMo
                </li>
                <li>
                  <code className="mono">speech-*</code> / <code className="mono">asr-*</code> / <code className="mono">minimax*</code> → 直连 MiniMax
                </li>
                <li>
                  <code className="mono">openai/*</code> / <code className="mono">gpt-4o*tts*</code> / <code className="mono">gpt-transcribe*</code> → 直连 OpenAI 池
                </li>
                <li>
                  <code className="mono">gemini-*</code> → 优先 Gemini 池
                </li>
              </ul>
            </div>

            <StatefulButton
              type="submit"
              size="sm"
              state={saveState}
              sound={false}
              loadingText="应用中…"
              successText="已热生效"
              errorText="保存失败"
              className="w-full h-9 rounded-[8px] text-xs font-medium"
            >
              保存模型与音色配置
            </StatefulButton>
          </form>
        </div>

        {/* Live TTS + STT Sandbox */}
        <section className="lg:col-span-2 rounded-[10px] border border-border bg-card p-4 space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <h2 className="text-sm font-semibold text-foreground">实时试听与回环测试台</h2>
              <p className="text-xs text-muted-foreground">
                直接复用 :8091 统一 IR 引擎与计费流水，支持指定任意协议实测 TTS 合成与 STT 转写
              </p>
            </div>
          </div>

          <div className="space-y-3">
            <label className="block space-y-1">
              <span className="text-xs font-medium text-muted-foreground">测试文本</span>
              <textarea
                rows={3}
                value={sampleText}
                onChange={(e) => setSampleText(e.target.value)}
                className="w-full rounded-[8px] border border-border bg-background px-3 py-2 text-sm text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring resize-y"
                placeholder="输入一段测试文本…"
              />
            </label>

            <Input
              label="语气 / 风格指令 (instructions，可选 — 支持 OpenAI / MiMo / Gemini)"
              placeholder="例如：温柔开心，语速稍慢"
              value={instructions}
              onChange={setInstructions}
              classNames={{
                label: "text-xs font-medium text-muted-foreground mb-1",
                field: "h-9 rounded-[8px] px-3 border-border bg-background",
                input: "text-xs",
              }}
            />

            <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
              <div className="space-y-1">
                <div className="text-xs font-medium text-muted-foreground">通道偏好</div>
                <Select
                  value={channelMode}
                  onValueChange={(v) => setChannelMode(v as "auto" | ProtocolKind)}
                  sound={false}
                >
                  <SelectTrigger className="h-9 rounded-[8px] px-3 text-xs">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="auto">自动路由（按优先级链）</SelectItem>
                    <SelectItem value="gemini">仅测试 Gemini 池</SelectItem>
                    <SelectItem value="openai">仅测试 OpenAI 池</SelectItem>
                    <SelectItem value="minimax">仅测试 MiniMax</SelectItem>
                    <SelectItem value="xiaomi_mimo">仅测试 小米 MiMo</SelectItem>
                  </SelectContent>
                </Select>
              </div>

              <div className="space-y-1">
                <div className="text-xs font-medium text-muted-foreground">试听音色</div>
                <Select value={testVoice} onValueChange={setTestVoice} sound={false}>
                  <SelectTrigger className="h-9 rounded-[8px] px-3 text-xs">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {sandboxVoices.map((v) => (
                      <SelectItem key={v.value} value={v.value}>
                        {v.value} · {v.note}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>

              <div className="space-y-1">
                <div className="text-xs font-medium text-muted-foreground">输出格式</div>
                <Select
                  value={testFormat}
                  onValueChange={(v) => setTestFormat(v as "mp3" | "wav" | "opus")}
                  sound={false}
                >
                  <SelectTrigger className="h-9 rounded-[8px] px-3 text-xs">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="mp3">mp3 (audio/mpeg)</SelectItem>
                    <SelectItem value="wav">wav (audio/wav)</SelectItem>
                    <SelectItem value="opus">opus (ogg/opus)</SelectItem>
                  </SelectContent>
                </Select>
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <StatefulButton
                type="button"
                size="sm"
                state={ttsState}
                disabled={!sampleText.trim()}
                sound={false}
                icon={<Volume2 className="h-3.5 w-3.5" />}
                loadingText="合成中…"
                successText="合成完成"
                errorText="合成失败"
                onClick={handleSynthesize}
                className="h-9 px-4 rounded-[8px] text-xs font-medium"
              >
                合成并试听
              </StatefulButton>

              {ttsResult ? (
                <StatefulButton
                  type="button"
                  variant="outline"
                  size="sm"
                  state={sttState}
                  sound={false}
                  loadingText="识别中…"
                  successText="回环完成"
                  errorText="识别失败"
                  onClick={handleRoundtripStt}
                  className="h-9 px-3.5 rounded-[8px] text-xs"
                >
                  用这段音频测 STT 回环
                </StatefulButton>
              ) : null}
            </div>
          </div>

          {ttsResult ? (
            <div className="rounded-[10px] border border-border bg-background p-3.5 space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <AnimatedBadge
                    size="sm"
                    status={ttsResult.fallbackUsed ? "warning" : "success"}
                  >
                    {ttsResult.provider}
                  </AnimatedBadge>
                  <span className="mono text-xs text-foreground">{ttsResult.model}</span>
                </div>
                <div className="flex items-center gap-3 mono tabular text-xs text-muted-foreground">
                  <span>{ttsResult.latencyMs} ms</span>
                  <span>{formatUsd(ttsResult.costUsd, 6)}</span>
                </div>
              </div>

              <div className="flex items-center gap-3">
                <Button
                  type="button"
                  variant="outline"
                  size="icon"
                  sound={false}
                  aria-label={playing ? "暂停试听" : "播放试听"}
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

          {/* Direct STT Mic / Upload Box */}
          <div className="rounded-[10px] border border-border bg-background p-3.5 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex items-center gap-2 text-xs text-muted-foreground">
                <Mic className="h-3.5 w-3.5 text-foreground" />
                <span>STT 实时校验（麦克风录音或上传音频文件）</span>
              </div>

              <div className="flex flex-wrap sm:flex-nowrap items-center gap-2 shrink-0">
                <VoiceNote
                  level={micLevel}
                  onRecordStart={handleMicStart}
                  onDiscard={handleMicDiscard}
                  onSend={handleMicSend}
                  maxDuration={45}
                  labels={{
                    record: "录音识别",
                    send: "发送识别",
                    discard: "取消录音",
                    recording: "正在录音",
                    sent: "已发送",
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
                  <span>上传音频</span>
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
      </div>

      {/* 4-Protocol Client Ingress Snippets */}
      <section className="rounded-[10px] border border-border bg-card p-4 space-y-3">
        <div>
          <h2 className="text-sm font-semibold text-foreground">多协议客户端接入示例 (:8091)</h2>
          <p className="text-xs text-muted-foreground">
            同时兼容 OpenAI / Gemini / MiniMax / 小米 MiMo 4 种入站格式并互转任意上游；鉴权支持{" "}
            <code className="mono">Bearer</code>、<code className="mono">x-goog-api-key</code> 与{" "}
            <code className="mono">api-key</code>
          </p>
        </div>

        <Tabs defaultValue="openai" sound={false}>
          <TabsList className="h-8">
            <TabsTrigger value="openai" className="text-xs px-2.5 py-1">
              OpenAI
            </TabsTrigger>
            <TabsTrigger value="gemini" className="text-xs px-2.5 py-1">
              Gemini
            </TabsTrigger>
            <TabsTrigger value="minimax" className="text-xs px-2.5 py-1">
              MiniMax
            </TabsTrigger>
            <TabsTrigger value="mimo" className="text-xs px-2.5 py-1">
              MiMo SSE
            </TabsTrigger>
          </TabsList>

          <TabsContent value="openai" className="mt-3">
            <div className="grid grid-cols-1 lg:grid-cols-3 gap-3">
              <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">TTS + Instructions (MP3)</span>
                  <CopyButton
                    value={curlOpenAiTts}
                    showLabel
                    sound={false}
                    labels={{ copy: "复制", copied: "已复制" }}
                    className="h-7 px-2.5 rounded-[7px] text-xs"
                  />
                </div>
                <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                  {curlOpenAiTts}
                </pre>
              </div>

              <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">TTS SSE (stream_format: sse)</span>
                  <CopyButton
                    value={curlOpenAiSse}
                    showLabel
                    sound={false}
                    labels={{ copy: "复制", copied: "已复制" }}
                    className="h-7 px-2.5 rounded-[7px] text-xs"
                  />
                </div>
                <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                  {curlOpenAiSse}
                </pre>
              </div>

              <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">STT 转写 (Multipart)</span>
                  <CopyButton
                    value={curlStt}
                    showLabel
                    sound={false}
                    labels={{ copy: "复制", copied: "已复制" }}
                    className="h-7 px-2.5 rounded-[7px] text-xs"
                  />
                </div>
                <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                  {curlStt}
                </pre>
              </div>
            </div>
          </TabsContent>

          <TabsContent value="gemini" className="mt-3">
            <div className="grid grid-cols-1 lg:grid-cols-2 gap-3">
              <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">:generateContent 同步</span>
                  <CopyButton
                    value={curlGeminiTts}
                    showLabel
                    sound={false}
                    labels={{ copy: "复制", copied: "已复制" }}
                    className="h-7 px-2.5 rounded-[7px] text-xs"
                  />
                </div>
                <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                  {curlGeminiTts}
                </pre>
              </div>

              <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">:streamGenerateContent?alt=sse 流式</span>
                  <CopyButton
                    value={curlGeminiStream}
                    showLabel
                    sound={false}
                    labels={{ copy: "复制", copied: "已复制" }}
                    className="h-7 px-2.5 rounded-[7px] text-xs"
                  />
                </div>
                <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                  {curlGeminiStream}
                </pre>
              </div>
            </div>
          </TabsContent>

          <TabsContent value="minimax" className="mt-3">
            <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
              <div className="flex items-center justify-between">
                <span className="text-xs font-medium text-muted-foreground">/v1/t2a_v2 同步 / SSE Hex 协议</span>
                <CopyButton
                  value={curlMinimaxTts}
                  showLabel
                  sound={false}
                  labels={{ copy: "复制", copied: "已复制" }}
                  className="h-7 px-2.5 rounded-[7px] text-xs"
                />
              </div>
              <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                {curlMinimaxTts}
              </pre>
            </div>
          </TabsContent>

          <TabsContent value="mimo" className="mt-3">
            <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
              <div className="flex items-center justify-between">
                <span className="text-xs font-medium text-muted-foreground">/v1/chat/completions audio.format SSE 流式</span>
                <CopyButton
                  value={curlMimoSse}
                  showLabel
                  sound={false}
                  labels={{ copy: "复制", copied: "已复制" }}
                  className="h-7 px-2.5 rounded-[7px] text-xs"
                />
              </div>
              <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                {curlMimoSse}
              </pre>
            </div>
          </TabsContent>
        </Tabs>
      </section>
    </div>
  );
}
