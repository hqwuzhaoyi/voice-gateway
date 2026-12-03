"use client";

import { Mic, Play, Square, Upload, Volume2 } from "lucide-react";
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
import { api, type AdminSettings, type TestSttResult, type TestTtsResult } from "@/lib/api";
import { GEMINI_FEMALE_VOICES, formatUsd } from "../types";

interface RoutingViewProps {
  settings: AdminSettings;
  onDataChanged: () => Promise<void>;
  notify: (status: "success" | "error" | "info", title: string, description?: string) => void;
}

export function RoutingView({ settings, onDataChanged, notify }: RoutingViewProps) {
  // Routing config state
  const [ttsModel, setTtsModel] = useState(settings.gemini_tts_model);
  const [sttModel, setSttModel] = useState(settings.gemini_stt_model);
  const [defaultVoice, setDefaultVoice] = useState(settings.gemini_default_voice);
  const [saveState, setSaveState] = useState<ButtonState>("idle");

  // TTS sandbox state
  const [sampleText, setSampleText] = useState(
    "你好，这是来自 voice-gateway 管理台的实时语音合成与回环测试。",
  );
  const [channelMode, setChannelMode] = useState<"auto" | "gemini" | "minimax">("auto");
  const [testVoice, setTestVoice] = useState(settings.gemini_default_voice);
  const [testFormat, setTestFormat] = useState<"mp3" | "wav" | "opus">("mp3");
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
    setTtsModel(settings.gemini_tts_model);
    setSttModel(settings.gemini_stt_model);
    setDefaultVoice(settings.gemini_default_voice);
    setTestVoice(settings.gemini_default_voice);
  }, [settings]);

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

  const handleSaveRouting = async (e: FormEvent) => {
    e.preventDefault();
    setSaveState("loading");
    try {
      await api.updateSettings({
        gemini_tts_model: ttsModel,
        gemini_stt_model: sttModel,
        gemini_default_voice: defaultVoice,
      });
      setSaveState("success");
      notify("success", "默认路由配置已热更新");
      await onDataChanged();
      setTimeout(() => setSaveState("idle"), 1500);
    } catch (err) {
      setSaveState("error");
      notify("error", "保存失败", err instanceof Error ? err.message : undefined);
      setTimeout(() => setSaveState("idle"), 1600);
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
      const res = await api.testStt(blob, filename);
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
      notify("error", "当前浏览器上下文不支持麦克风录音", "HTTP 非本机地址可能受安全限制，可改用上方回环或上传文件测试");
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

  const curlTts = `curl -sS -X POST http://${originHost}:8091/v1/audio/speech \\
  -H "Content-Type: application/json" \\
  -d '{"model":"tts-1","voice":"${defaultVoice}","input":"你好，世界","response_format":"opus"}' \\
  --output speech.ogg`;

  const curlStt = `curl -sS -X POST http://${originHost}:8091/v1/audio/transcriptions \\
  -F "file=@speech.ogg" \\
  -F "model=whisper-1"`;

  return (
    <div className="space-y-5">
      <div className="grid grid-cols-1 lg:grid-cols-3 gap-4">
        {/* Default Routing Rules */}
        <form
          onSubmit={handleSaveRouting}
          className="rounded-[10px] border border-border bg-card p-4 space-y-4 flex flex-col justify-between"
        >
          <div className="space-y-4">
            <div>
              <h2 className="text-sm font-semibold text-foreground">默认路由策略</h2>
              <p className="text-xs text-muted-foreground">
                保存后实时热生效，无需重启容器或网关进程
              </p>
            </div>

            <Input
              label="Gemini 默认 TTS 模型"
              value={ttsModel}
              onChange={setTtsModel}
              classNames={{
                label: "text-xs font-medium text-muted-foreground mb-1",
                field: "h-9 rounded-[8px] px-3 border-border bg-background",
                input: "text-xs mono",
              }}
            />

            <Input
              label="Gemini 默认 STT 模型"
              value={sttModel}
              onChange={setSttModel}
              classNames={{
                label: "text-xs font-medium text-muted-foreground mb-1",
                field: "h-9 rounded-[8px] px-3 border-border bg-background",
                input: "text-xs mono",
              }}
            />

            <div className="space-y-1">
              <div className="text-xs font-medium text-muted-foreground">
                Gemini 默认女声音色
              </div>
              <Select value={defaultVoice} onValueChange={setDefaultVoice}>
                <SelectTrigger className="h-9 rounded-[8px] px-3 text-xs">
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

            <div className="rounded-[8px] border border-border bg-background p-3 text-xs space-y-1">
              <div className="font-medium text-foreground">模型强制分流规则</div>
              <p className="text-muted-foreground">
                请求携带 <code className="mono">speech-*</code> /{" "}
                <code className="mono">asr-*</code> / <code className="mono">minimax*</code>{" "}
                时直接路由到 MiniMax；其余默认音色与 OpenAI 别名自动映射到当前 Gemini 默认音色。
              </p>
            </div>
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
            保存路由配置
          </StatefulButton>
        </form>

        {/* Live TTS + STT Sandbox */}
        <section className="lg:col-span-2 rounded-[10px] border border-border bg-card p-4 space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <h2 className="text-sm font-semibold text-foreground">实时试听与回环测试台</h2>
              <p className="text-xs text-muted-foreground">
                直接复用 :8091 核心路由与计费流水，支持 TTS 合成播放与 STT 闭环检验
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

            <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
              <div className="space-y-1">
                <div className="text-xs font-medium text-muted-foreground">通道偏好</div>
                <Select
                  value={channelMode}
                  onValueChange={(v) => setChannelMode(v as "auto" | "gemini" | "minimax")}
                >
                  <SelectTrigger className="h-9 rounded-[8px] px-3 text-xs">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="auto">自动路由（推荐）</SelectItem>
                    <SelectItem value="gemini">仅测试 Gemini 池</SelectItem>
                    <SelectItem value="minimax">仅测试 MiniMax</SelectItem>
                  </SelectContent>
                </Select>
              </div>

              <div className="space-y-1">
                <div className="text-xs font-medium text-muted-foreground">试听音色</div>
                <Select value={testVoice} onValueChange={setTestVoice}>
                  <SelectTrigger className="h-9 rounded-[8px] px-3 text-xs">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {GEMINI_FEMALE_VOICES.map((v) => (
                      <SelectItem key={v.value} value={v.value}>
                        {v.value}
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

      {/* Client Snippets */}
      <section className="rounded-[10px] border border-border bg-card p-4 space-y-3">
        <div>
          <h2 className="text-sm font-semibold text-foreground">客户端接入示例 (:8091)</h2>
          <p className="text-xs text-muted-foreground">
            OpenAI 协议零改动接入；如需带鉴权请附加{" "}
            <code className="mono">-H &quot;Authorization: Bearer $GATEWAY_API_KEY&quot;</code>
          </p>
        </div>

        <div className="grid grid-cols-1 lg:grid-cols-2 gap-3">
          <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
            <div className="flex items-center justify-between">
              <span className="text-xs font-medium text-muted-foreground">TTS 合成 (Ogg/Opus)</span>
              <CopyButton
                value={curlTts}
                showLabel
                sound={false}
                labels={{ copy: "复制", copied: "已复制" }}
                className="h-7 px-2.5 rounded-[7px] text-xs"
              />
            </div>
            <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
              {curlTts}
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
      </section>
    </div>
  );
}
