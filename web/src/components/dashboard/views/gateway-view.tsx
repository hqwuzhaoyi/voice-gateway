"use client";

import {
  Check,
  Copy,
  KeyRound,
  Pencil,
  Plus,
  RefreshCw,
  Server,
  Trash2,
  X,
} from "lucide-react";
import { useEffect, useMemo, useState, type FormEvent } from "react";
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
import { Switch } from "@/components/motion/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/motion/tabs";
import {
  api,
  type GatewayInfoData,
  type GatewayTokenItem,
  type ProviderSummaryItem,
} from "@/lib/api";
import { useAppI18n, type AppLocale } from "@/lib/app-i18n";
import { cn } from "@/lib/utils";
import { formatTs, formatUsd } from "../types";

interface GatewayViewProps {
  data: GatewayInfoData;
  providerSummaries?: ProviderSummaryItem[];
  onDataChanged: () => Promise<void>;
  notify: (status: "success" | "error" | "info", title: string, description?: string) => void;
}

type AddrMode = "lan" | "local" | "public";
type CatalogProviderFilter =
  | "all"
  | "gemini"
  | "openai"
  | "minimax"
  | "xiaomi_mimo"
  | "group_alias";
type CatalogSubTab = "models" | "voices";

function getProtocolBadges(lang: AppLocale): Record<string, { short: string; label: string }> {
  return {
    "voice-gateway": { short: "AUTO", label: lang === "en" ? "Auto Route" : "通用路由" },
    openai: { short: "OAI", label: "OpenAI" },
    gemini: { short: "GEM", label: "Gemini" },
    minimax: { short: "MM", label: "MiniMax" },
    xiaomi_mimo: { short: "MiMo", label: lang === "en" ? "Xiaomi MiMo" : "小米 MiMo" },
    group: { short: "GROUP", label: lang === "en" ? "Route Group" : "路由组" },
    alias: { short: "ALIAS", label: lang === "en" ? "Custom Alias" : "自定义别名" },
  };
}

function getCatalogFilters(lang: AppLocale): { id: CatalogProviderFilter; label: string }[] {
  return [
    { id: "all", label: lang === "en" ? "All" : "全部" },
    { id: "gemini", label: "Gemini" },
    { id: "openai", label: "OpenAI" },
    { id: "minimax", label: "MiniMax" },
    { id: "xiaomi_mimo", label: lang === "en" ? "Xiaomi MiMo" : "小米 MiMo" },
    { id: "group_alias", label: lang === "en" ? "Groups & Aliases" : "路由组 & 别名" },
  ];
}

function getGenderLabels(lang: AppLocale): Record<string, string> {
  return lang === "en"
    ? { female: "Female", male: "Male", neutral: "Neutral" }
    : { female: "女声", male: "男声", neutral: "中性" };
}

function formatCompactTokens(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "0";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(n);
}

function formatUsageSegment(
  label: string,
  reqs: number,
  toks: number,
  usd: number,
  lang: AppLocale,
): string {
  if (reqs <= 0) return `${label} —`;
  const unit = lang === "en" ? "reqs" : "次";
  return `${label} ${reqs} ${unit} · ${formatCompactTokens(toks)} tok · ${formatUsd(usd, 4)}`;
}

export function GatewayView({
  data,
  providerSummaries = [],
  onDataChanged,
  notify,
}: GatewayViewProps) {
  const { lang, tr } = useAppI18n();
  const protocolBadge = getProtocolBadges(lang);
  const catalogFilters = getCatalogFilters(lang);
  const genderLabels = getGenderLabels(lang);
  const [originHost, setOriginHost] = useState("192.168.2.27");
  const [effectivePort, setEffectivePort] = useState(data.listen_port);
  const [addrMode, setAddrMode] = useState<AddrMode>("lan");
  const [editingPublicUrl, setEditingPublicUrl] = useState(false);
  const [publicUrlDraft, setPublicUrlDraft] = useState(data.gateway_public_url);
  const [savingPublicUrl, setSavingPublicUrl] = useState(false);

  // Gateway token create / reveal / rotate / delete
  const [showCreateForm, setShowCreateForm] = useState(false);
  const [newName, setNewName] = useState("");
  const [newNote, setNewNote] = useState("");
  const [createState, setCreateState] = useState<ButtonState>("idle");
  const [revealedBanner, setRevealedBanner] = useState<{
    name: string;
    secret: string;
    reason: "created" | "rotated" | "fallback";
  } | null>(null);
  const [copiedTokenId, setCopiedTokenId] = useState<number | null>(null);
  const [confirmRotateId, setConfirmRotateId] = useState<number | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<number | null>(null);

  // Quick snippets token selection
  const [snippetTokenId, setSnippetTokenId] = useState<string>("__env__");
  const [snippetSecret, setSnippetSecret] = useState<string>("$GATEWAY_API_KEY");

  // Models & voices filter
  const [catalogTab, setCatalogTab] = useState<CatalogSubTab>("models");
  const [providerFilter, setProviderFilter] = useState<CatalogProviderFilter>("all");
  const [modelQuery, setModelQuery] = useState("");

  useEffect(() => {
    if (typeof window !== "undefined") {
      if (window.location.hostname) {
        setOriginHost(window.location.hostname);
      }
      // Coolify maps container port 8090 -> host 8091 while admin stays on 8092
      if (window.location.port === "8092" && data.listen_port === 8090) {
        setEffectivePort(8091);
      } else {
        setEffectivePort(data.listen_port);
      }
    }
  }, [data.listen_port]);

  useEffect(() => {
    setPublicUrlDraft(data.gateway_public_url);
  }, [data.gateway_public_url]);

  const lanBase = `http://${originHost}:${effectivePort}`;
  const localBase = `http://127.0.0.1:${effectivePort}`;
  const publicBase = data.gateway_public_url.trim();
  const activeBase =
    addrMode === "public" && publicBase
      ? publicBase
      : addrMode === "local"
        ? localBase
        : lanBase;
  const wsBase = activeBase
    .replace(/^https:\/\//i, "wss://")
    .replace(/^http:\/\//i, "ws://");

  const handleSavePublicUrl = async (e: FormEvent) => {
    e.preventDefault();
    setSavingPublicUrl(true);
    try {
      await api.updateSettings({ gateway_public_url: publicUrlDraft.trim() });
      setEditingPublicUrl(false);
      notify("success", tr("公网入口地址已保存", "Public URL saved"));
      await onDataChanged();
    } catch (err) {
      notify("error", tr("保存失败", "Save failed"), err instanceof Error ? err.message : undefined);
    } finally {
      setSavingPublicUrl(false);
    }
  };

  const handleCreateToken = async (e: FormEvent) => {
    e.preventDefault();
    if (!newName.trim()) {
      notify(
        "error",
        tr("请填写客户端密钥名称（如 OpenClaw / Memos）", "Enter a client token name (e.g. OpenClaw / Memos)"),
      );
      return;
    }
    setCreateState("loading");
    try {
      const res = await api.createToken(newName.trim(), newNote.trim());
      setCreateState("success");
      setRevealedBanner({
        name: res.token.name,
        secret: res.secret,
        reason: "created",
      });
      setNewName("");
      setNewNote("");
      setShowCreateForm(false);
      notify("success", tr(`已创建网关密钥「${res.token.name}」`, `Token "${res.token.name}" created`));
      await onDataChanged();
      setTimeout(() => setCreateState("idle"), 1000);
    } catch (err) {
      setCreateState("error");
      notify("error", tr("创建密钥失败", "Failed to create token"), err instanceof Error ? err.message : undefined);
      setTimeout(() => setCreateState("idle"), 1500);
    }
  };

  const handleCopyTokenSecret = async (tok: GatewayTokenItem) => {
    try {
      const res = await api.revealToken(tok.id);
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        try {
          await navigator.clipboard.writeText(res.secret);
          setCopiedTokenId(tok.id);
          notify("success", tr(`已复制密钥「${tok.name}」`, `Copied token "${tok.name}"`));
          setTimeout(() => {
            setCopiedTokenId((cur) => (cur === tok.id ? null : cur));
          }, 1800);
          return;
        } catch {
          // Fall back to visible banner when clipboard is blocked on non-HTTPS origin
        }
      }
      setRevealedBanner({
        name: tok.name,
        secret: res.secret,
        reason: "fallback",
      });
      notify(
        "info",
        tr(`已在上方展示「${tok.name}」明文密钥`, `Showing "${tok.name}" token secret above`),
        tr("可直接点击右侧复制按钮", "Click Copy on the right"),
      );
    } catch (err) {
      notify("error", tr("读取密钥失败", "Failed to reveal token"), err instanceof Error ? err.message : undefined);
    }
  };

  const handleToggleToken = async (tok: GatewayTokenItem, nextEnabled: boolean) => {
    try {
      await api.updateToken(tok.id, { enabled: nextEnabled });
      notify(
        "success",
        nextEnabled
          ? tr(`已启用「${tok.name}」`, `Enabled "${tok.name}"`)
          : tr(`已停用「${tok.name}」`, `Disabled "${tok.name}"`),
      );
      await onDataChanged();
    } catch (err) {
      notify("error", tr("状态更新失败", "Status update failed"), err instanceof Error ? err.message : undefined);
    }
  };

  const handleRotateToken = async (tok: GatewayTokenItem) => {
    try {
      const res = await api.rotateToken(tok.id);
      setConfirmRotateId(null);
      setRevealedBanner({
        name: res.token.name,
        secret: res.secret,
        reason: "rotated",
      });
      if (snippetTokenId === String(tok.id)) {
        setSnippetSecret(res.secret);
      }
      notify(
        "success",
        tr(`已轮换「${tok.name}」密钥`, `Rotated "${tok.name}"`),
        tr("旧密钥已立即失效", "Previous token revoked immediately"),
      );
      await onDataChanged();
    } catch (err) {
      notify("error", tr("轮换失败", "Rotation failed"), err instanceof Error ? err.message : undefined);
    }
  };

  const handleDeleteToken = async (tok: GatewayTokenItem) => {
    try {
      await api.deleteToken(tok.id);
      setConfirmDeleteId(null);
      if (snippetTokenId === String(tok.id)) {
        setSnippetTokenId("__env__");
        setSnippetSecret("$GATEWAY_API_KEY");
      }
      notify("success", tr(`已删除网关密钥「${tok.name}」`, `Deleted token "${tok.name}"`));
      await onDataChanged();
    } catch (err) {
      notify("error", tr("删除失败", "Delete failed"), err instanceof Error ? err.message : undefined);
    }
  };

  const handleSnippetTokenSelect = async (val: string) => {
    setSnippetTokenId(val);
    if (val === "__env__") {
      setSnippetSecret("$GATEWAY_API_KEY");
      return;
    }
    const idNum = Number(val);
    if (!Number.isFinite(idNum)) return;
    try {
      const res = await api.revealToken(idNum);
      setSnippetSecret(res.secret);
    } catch (err) {
      notify("error", tr("填充密钥失败", "Failed to load token"), err instanceof Error ? err.message : undefined);
    }
  };

  const defaultModelKeys = useMemo(() => {
    const set = new Set<string>();
    for (const p of providerSummaries) {
      if (p.tts_model) set.add(`${p.protocol}:${p.tts_model}`);
      if (p.stt_model) set.add(`${p.protocol}:${p.stt_model}`);
      for (const m of p.models) {
        if (m.is_default) set.add(`${p.protocol}:${m.id}`);
      }
    }
    return set;
  }, [providerSummaries]);

  const filteredModels = useMemo(() => {
    const q = modelQuery.trim().toLowerCase();
    return data.models.filter((m) => {
      if (providerFilter === "group_alias") {
        if (
          m.protocol !== "group" &&
          m.protocol !== "alias" &&
          m.protocol !== "voice-gateway"
        ) {
          return false;
        }
      } else if (providerFilter !== "all" && m.protocol !== providerFilter) {
        return false;
      }
      if (!q) return true;
      return (
        m.id.toLowerCase().includes(q) ||
        m.protocol.toLowerCase().includes(q) ||
        m.note.toLowerCase().includes(q) ||
        m.alias_target.toLowerCase().includes(q)
      );
    });
  }, [data.models, providerFilter, modelQuery]);

  const allVoices = useMemo(
    () =>
      providerSummaries.flatMap((p) =>
        p.voices.map((v) => ({
          ...v,
          protocol: p.protocol,
          providerShort: p.short,
          providerLabel: p.label,
        })),
      ),
    [providerSummaries],
  );

  const filteredVoices = useMemo(() => {
    const q = modelQuery.trim().toLowerCase();
    return allVoices.filter((v) => {
      if (providerFilter === "group_alias") return false;
      if (providerFilter !== "all" && v.protocol !== providerFilter) {
        return false;
      }
      if (!q) return true;
      const genderLabel = genderLabels[v.gender] ?? v.gender;
      return (
        v.id.toLowerCase().includes(q) ||
        v.label.toLowerCase().includes(q) ||
        v.note.toLowerCase().includes(q) ||
        v.protocol.toLowerCase().includes(q) ||
        v.providerShort.toLowerCase().includes(q) ||
        v.providerLabel.toLowerCase().includes(q) ||
        genderLabel.toLowerCase().includes(q)
      );
    });
  }, [allVoices, providerFilter, modelQuery, genderLabels]);

  const allModelIdsText = filteredModels.map((m) => m.id).join("\n");
  const allVoiceIdsText = filteredVoices.map((v) => v.id).join("\n");

  const curlOpenAiTts = `curl -sS -X POST ${activeBase}/v1/audio/speech \\
  -H "Authorization: Bearer ${snippetSecret}" \\
  -H "Content-Type: application/json" \\
  -d '{"model":"tts-1","voice":"coral","input":"你好，世界","response_format":"mp3"}' \\
  --output speech.mp3`;

  const curlOpenAiStt = `curl -sS -X POST ${activeBase}/v1/audio/transcriptions \\
  -H "Authorization: Bearer ${snippetSecret}" \\
  -F "file=@speech.mp3" \\
  -F "model=whisper-1"`;

  const curlGeminiTts = `curl -sS -X POST ${activeBase}/v1beta/models/gemini-3.8-flash-tts:generateContent \\
  -H "x-goog-api-key: ${snippetSecret}" \\
  -H "Content-Type: application/json" \\
  -d '{"contents":[{"parts":[{"text":"你好，Gemini 原生协议接入"}]}]}'`;

  const curlMinimaxTts = `curl -sS -X POST ${activeBase}/v1/t2a_v2 \\
  -H "Authorization: Bearer ${snippetSecret}" \\
  -H "Content-Type: application/json" \\
  -d '{"model":"speech-2.8-turbo","text":"你好，MiniMax 原生协议接入","voice_setting":{"voice_id":"female-shaonv"},"audio_setting":{"format":"mp3"}}'`;

  const curlMimoSse = `curl -N -X POST ${activeBase}/v1/chat/completions \\
  -H "Authorization: Bearer ${snippetSecret}" \\
  -H "Content-Type: application/json" \\
  -d '{"model":"mimo-v2.5-tts","stream":true,"audio":{"format":"mp3","voice":"冰糖"},"messages":[{"role":"assistant","content":"你好，小米 MiMo SSE 语音合成"}]}'`;

  const curlRealtimeDuplex = `websocat "${wsBase}/v1/realtime?model=gpt-realtime-2.1-mini" \\
  -H "Authorization: Bearer ${snippetSecret}" \\
  -H "OpenAI-Beta: realtime=v1"`;

  const curlRealtimeTrans = `# ${tr("URL（实时转写 intent 或浏览器子协议鉴权）", "URL (realtime transcription intent or subprotocol auth)")}
${wsBase}/v1/realtime?intent=transcription

# ${tr("浏览器 WebSocket 无法传 Header 时可用 Sec-WebSocket-Protocol:", "When browser WebSocket cannot send custom headers, use Sec-WebSocket-Protocol:")}
# realtime, openai-insecure-api-key.${snippetSecret}`;

  return (
    <div className="space-y-5">
      {/* Section 1: Gateway Status & Entrypoint URLs */}
      <section className="rounded-[10px] border border-border bg-card p-4 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-start gap-3 min-w-0">
            <div className="h-9 w-9 rounded-[8px] border border-border bg-background grid place-items-center text-foreground shrink-0">
              <Server className="h-4 w-4" />
            </div>
            <div className="min-w-0 space-y-0.5">
              <div className="flex flex-wrap items-center gap-2">
                <h2 className="text-sm font-semibold text-foreground">
                  {tr("语音网关", "Voice Gateway")}
                </h2>
                <AnimatedBadge size="sm" status="success">
                  {tr("运行中", "Running")}
                </AnimatedBadge>
                <span className="mono text-[11px] text-muted-foreground">v{data.version}</span>
              </div>
              <p className="text-xs text-muted-foreground">
                {tr(
                  `${data.models.length} 个模型 · ${data.protocols.length} 种协议，一个地址 · ${data.active_channels}/${data.total_channels} 上游通道活跃`,
                  `${data.models.length} models · ${data.protocols.length} protocols, one gateway · ${data.active_channels}/${data.total_channels} upstream channels active`,
                )}
              </p>
            </div>
          </div>

          <Tabs
            value={addrMode}
            onValueChange={(v) => setAddrMode(v as AddrMode)}
            variant="segment"
            sound={false}
          >
            <TabsList className="h-8">
              <TabsTrigger value="lan" className="text-xs px-2.5 py-1">
                {tr("局域网", "LAN")}
              </TabsTrigger>
              <TabsTrigger value="local" className="text-xs px-2.5 py-1">
                {tr("本机", "Local")}
              </TabsTrigger>
              <TabsTrigger value="public" className="text-xs px-2.5 py-1">
                {tr("公网", "Public")}
              </TabsTrigger>
            </TabsList>
          </Tabs>
        </div>

        <div className="rounded-[8px] border border-border bg-background divide-y divide-border">
          {/* Row 1: OpenAI / MiMo /v1 Base URL */}
          <div className="px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-3 min-w-0">
              <span className="text-xs text-muted-foreground w-44 shrink-0">
                OpenAI / MiMo (Base URL)
              </span>
              <span className="mono text-xs text-foreground truncate">
                {activeBase}/v1
              </span>
            </div>
            <CopyButton
              value={`${activeBase}/v1`}
              showLabel
              sound={false}
              labels={{ copy: tr("复制 URL", "Copy URL"), copied: tr("已复制", "Copied") }}
              className="h-7 px-2.5 rounded-[7px] text-xs shrink-0"
            />
          </div>

          {/* Row 2: Root Origin for Gemini / MiniMax */}
          <div className="px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-3 min-w-0">
              <span className="text-xs text-muted-foreground w-44 shrink-0">
                {tr("网关根地址 (Gemini / MiniMax)", "Gateway Origin (Gemini / MiniMax)")}
              </span>
              <span className="mono text-xs text-foreground truncate">
                {activeBase}
              </span>
            </div>
            <CopyButton
              value={activeBase}
              showLabel
              sound={false}
              labels={{ copy: tr("复制根地址", "Copy Origin"), copied: tr("已复制", "Copied") }}
              className="h-7 px-2.5 rounded-[7px] text-xs shrink-0"
            />
          </div>

          {/* Row 2b: OpenAI Realtime WebSocket URL */}
          <div className="px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-3 min-w-0">
              <span className="text-xs text-muted-foreground w-44 shrink-0">
                Realtime WebSocket (/v1/realtime)
              </span>
              <span className="mono text-xs text-foreground truncate">
                {wsBase}/v1/realtime
              </span>
            </div>
            <CopyButton
              value={`${wsBase}/v1/realtime`}
              showLabel
              sound={false}
              labels={{ copy: tr("复制 WS URL", "Copy WS URL"), copied: tr("已复制", "Copied") }}
              className="h-7 px-2.5 rounded-[7px] text-xs shrink-0"
            />
          </div>

          {/* Row 3: Optional Public / Cloudflare Tunnel URL */}
          {(publicBase || addrMode === "public" || editingPublicUrl) ? (
            <div className="px-3.5 py-2.5 space-y-2">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-3 min-w-0 flex-1">
                  <span className="text-xs text-muted-foreground w-44 shrink-0">
                    {tr("公网域名 (CF Tunnel)", "Public Domain (Tunnel)")}
                  </span>
                  {!editingPublicUrl ? (
                    publicBase ? (
                      <span className="mono text-xs text-foreground truncate">
                        {publicBase}
                      </span>
                    ) : (
                      <span className="text-xs text-muted-foreground">
                        {tr(
                          "尚未设置（可填如 https://voice-gateway.example.com）",
                          "Not configured (e.g. https://voice-gateway.example.com)",
                        )}
                      </span>
                    )
                  ) : null}
                </div>

                {!editingPublicUrl ? (
                  <div className="flex items-center gap-1.5 shrink-0">
                    {publicBase ? (
                      <CopyButton
                        value={`${publicBase}/v1`}
                        showLabel
                        sound={false}
                        labels={{ copy: tr("复制 /v1", "Copy /v1"), copied: tr("已复制", "Copied") }}
                        className="h-7 px-2.5 rounded-[7px] text-xs"
                      />
                    ) : null}
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      sound={false}
                      onClick={() => setEditingPublicUrl(true)}
                      className="h-7 px-2 rounded-[7px] text-xs"
                    >
                      <Pencil className="h-3 w-3" />
                      {publicBase ? tr("修改", "Edit") : tr("配置公网地址", "Set Public URL")}
                    </Button>
                  </div>
                ) : null}
              </div>

              {editingPublicUrl ? (
                <form
                  onSubmit={handleSavePublicUrl}
                  className="flex flex-wrap items-center gap-2 pt-1"
                >
                  <div className="flex-1 min-w-[220px]">
                    <Input
                      placeholder="https://voice-gateway.example.com"
                      value={publicUrlDraft}
                      onChange={setPublicUrlDraft}
                      classNames={{
                        field: "h-8 rounded-[7px] px-2.5 border-border bg-card",
                        input: "text-xs mono",
                      }}
                    />
                  </div>
                  <Button
                    type="submit"
                    variant="primary"
                    size="sm"
                    sound={false}
                    disabled={savingPublicUrl}
                    className="h-8 px-3 rounded-[7px] text-xs"
                  >
                    {savingPublicUrl ? tr("保存中…", "Saving…") : tr("保存", "Save")}
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    sound={false}
                    onClick={() => {
                      setPublicUrlDraft(data.gateway_public_url);
                      setEditingPublicUrl(false);
                    }}
                    className="h-8 px-2.5 rounded-[7px] text-xs"
                  >
                    {tr("取消", "Cancel")}
                  </Button>
                </form>
              ) : null}
            </div>
          ) : (
            <div className="px-3.5 py-2 flex items-center justify-between gap-2 text-xs text-muted-foreground">
              <span>
                {tr(
                  "已挂载公网域名（如 Cloudflare Tunnel）？",
                  "Have a public domain (e.g. Cloudflare Tunnel)?",
                )}
              </span>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                sound={false}
                onClick={() => setEditingPublicUrl(true)}
                className="h-7 px-2 rounded-[7px] text-xs whitespace-nowrap shrink-0"
              >
                <Pencil className="h-3 w-3 shrink-0" />
                {tr("设置公网地址", "Set Public URL")}
              </Button>
            </div>
          )}
        </div>
      </section>

      {/* Section 2: Gateway Client Tokens */}
      <section className="rounded-[10px] border border-border bg-card p-4 space-y-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold text-foreground">
              {tr("网关密钥", "Gateway Tokens")}
            </h2>
            <p className="text-xs text-muted-foreground">
              {tr(
                "为每个客户端创建独立网关密钥，按客户端分别统计调用次数、Token 与费用并支持一键复制或吊销",
                "Issue per-client API keys with isolated request, token, and spend attribution.",
              )}
            </p>
          </div>
          <Button
            type="button"
            variant="primary"
            size="sm"
            sound={false}
            onClick={() => setShowCreateForm((v) => !v)}
            className="h-8 px-3 rounded-[8px] text-xs"
          >
            <Plus className="h-3.5 w-3.5" />
            {tr("添加网关密钥", "New Token")}
          </Button>
        </div>

        {(showCreateForm || data.tokens.length === 0) ? (
          <form
            onSubmit={handleCreateToken}
            className="rounded-[8px] border border-border bg-background p-3 flex flex-wrap items-end gap-2.5"
          >
            <div className="flex-1 min-w-[180px]">
              <Input
                label={tr("客户端名称", "Client Name")}
                placeholder={tr("例如 OpenClaw / Memos / Alma", "e.g. OpenClaw / Memos / Alma")}
                value={newName}
                onChange={setNewName}
                classNames={{
                  label: "text-[11px] font-medium text-muted-foreground mb-1",
                  field: "h-8 rounded-[7px] px-2.5 border-border bg-card",
                  input: "text-xs",
                }}
              />
            </div>
            <div className="flex-1 min-w-[180px]">
              <Input
                label={tr("备注（可选）", "Note (optional)")}
                placeholder={tr("例如 家庭笔记本语音插件", "e.g. MacBook voice plugin")}
                value={newNote}
                onChange={setNewNote}
                classNames={{
                  label: "text-[11px] font-medium text-muted-foreground mb-1",
                  field: "h-8 rounded-[7px] px-2.5 border-border bg-card",
                  input: "text-xs",
                }}
              />
            </div>
            <div className="flex items-center gap-1.5">
              <StatefulButton
                type="submit"
                size="sm"
                state={createState}
                sound={false}
                loadingText={tr("生成中…", "Creating…")}
                successText={tr("已生成", "Created")}
                errorText={tr("失败", "Failed")}
                className="h-8 px-3.5 rounded-[7px] text-xs"
              >
                {tr("创建密钥", "Create Token")}
              </StatefulButton>
              {data.tokens.length > 0 ? (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  sound={false}
                  onClick={() => setShowCreateForm(false)}
                  className="h-8 px-2.5 rounded-[7px] text-xs"
                >
                  {tr("取消", "Cancel")}
                </Button>
              ) : null}
            </div>
          </form>
        ) : null}

        {revealedBanner ? (
          <div className="rounded-[8px] border border-[var(--status-ok-fg)]/30 bg-background px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2">
            <div className="min-w-0 space-y-0.5">
              <div className="flex items-center gap-2 text-xs">
                <AnimatedBadge size="sm" status="success">
                  {revealedBanner.reason === "created"
                    ? tr("新建密钥已就绪", "Token Ready")
                    : revealedBanner.reason === "rotated"
                      ? tr("密钥已轮换", "Token Rotated")
                      : tr("明文密钥", "Secret Key")}
                </AnimatedBadge>
                <span className="font-medium text-foreground">{revealedBanner.name}</span>
              </div>
              <div className="mono text-xs text-foreground break-all select-all">
                {revealedBanner.secret}
              </div>
            </div>
            <div className="flex items-center gap-1.5 shrink-0">
              <CopyButton
                value={revealedBanner.secret}
                showLabel
                sound={false}
                labels={{ copy: tr("复制密钥", "Copy Token"), copied: tr("已复制", "Copied") }}
                className="h-7 px-2.5 rounded-[7px] text-xs"
              />
              <Button
                type="button"
                variant="ghost"
                size="icon"
                sound={false}
                aria-label={tr("关闭密钥提示", "Dismiss token banner")}
                onClick={() => setRevealedBanner(null)}
                className="h-7 w-7 rounded-[7px]"
              >
                <X className="h-3.5 w-3.5" />
              </Button>
            </div>
          </div>
        ) : null}

        {data.tokens.length === 0 ? (
          <div className="rounded-[8px] border border-dashed border-border py-6 text-center text-xs text-muted-foreground">
            {tr(
              "尚未创建独立的客户端网关密钥。上方填写名称即可一键生成 sk-vg-... 密钥。",
              "No client gateway tokens yet. Enter a name above to issue an sk-vg-... key.",
            )}
          </div>
        ) : (
          <div className="rounded-[8px] border border-border bg-background divide-y divide-border">
            {data.tokens.map((tok) => {
              const isCopied = copiedTokenId === tok.id;
              const isRotating = confirmRotateId === tok.id;
              const isDeleting = confirmDeleteId === tok.id;
              return (
                <div
                  key={tok.id}
                  className="px-3.5 py-3 flex flex-wrap items-center justify-between gap-3"
                >
                  <div className="min-w-0 space-y-1 flex-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span
                        className={cn(
                          "h-2 w-2 rounded-full shrink-0",
                          tok.enabled ? "bg-foreground" : "bg-muted-foreground/35",
                        )}
                      />
                      <span className="text-sm font-medium text-foreground">
                        {tok.name}
                      </span>
                      <button
                        type="button"
                        onClick={() => void handleCopyTokenSecret(tok)}
                        title={tr("点击复制完整密钥", "Click to copy full key")}
                        className="inline-flex items-center gap-1.5 mono text-[11px] px-2 py-0.5 rounded-[6px] border border-border bg-card text-muted-foreground hover:text-foreground hover:bg-muted/60 transition-colors cursor-pointer whitespace-nowrap shrink-0"
                      >
                        <span>{tok.masked_token}</span>
                        {isCopied ? (
                          <Check className="h-3 w-3 text-[var(--status-ok-fg)]" />
                        ) : (
                          <Copy className="h-3 w-3" />
                        )}
                      </button>
                      {!tok.enabled ? (
                        <AnimatedBadge size="sm" status="neutral">
                          {tr("已停用", "Disabled")}
                        </AnimatedBadge>
                      ) : null}
                      {tok.note ? (
                        <span className="text-xs text-muted-foreground truncate">
                          {tok.note}
                        </span>
                      ) : null}
                    </div>

                    <div className="flex flex-wrap items-center gap-x-4 gap-y-0.5 mono tabular text-[11px] text-muted-foreground pl-4">
                      <span>
                        {formatUsageSegment(tr("今天", "Today"), tok.today_requests, tok.today_tokens, tok.today_spent_usd, lang)}
                      </span>
                      <span>
                        {formatUsageSegment(tr("本月", "Month"), tok.month_requests, tok.month_tokens, tok.month_spent_usd, lang)}
                      </span>
                      <span>
                        {formatUsageSegment(tr("累计", "Total"), tok.total_requests, tok.total_tokens, tok.total_spent_usd, lang)}
                      </span>
                      {tok.last_used_at > 0 ? (
                        <span>
                          {tr("最近调用", "Last used")} {formatTs(tok.last_used_at)}
                        </span>
                      ) : null}
                    </div>
                  </div>

                  <div className="flex items-center gap-1.5 shrink-0">
                    <Switch
                      checked={tok.enabled}
                      onCheckedChange={(v) => void handleToggleToken(tok, v)}
                      sound={false}
                      aria-label={tr(`切换密钥 ${tok.name} 启用状态`, `Toggle token ${tok.name}`)}
                    />

                    {isRotating ? (
                      <div className="flex items-center gap-1">
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          sound={false}
                          onClick={() => void handleRotateToken(tok)}
                          className="h-7 px-2 rounded-[6px] text-xs"
                        >
                          {tr("确认轮换", "Confirm Rotate")}
                        </Button>
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          sound={false}
                          onClick={() => setConfirmRotateId(null)}
                          className="h-7 px-2 rounded-[6px] text-xs"
                        >
                          {tr("取消", "Cancel")}
                        </Button>
                      </div>
                    ) : (
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        sound={false}
                        onClick={() => {
                          setConfirmDeleteId(null);
                          setConfirmRotateId(tok.id);
                        }}
                        className="h-7 px-2 rounded-[6px] text-xs text-muted-foreground hover:text-foreground"
                      >
                        <RefreshCw className="h-3 w-3" />
                        {tr("轮换", "Rotate")}
                      </Button>
                    )}

                    {isDeleting ? (
                      <div className="flex items-center gap-1">
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          sound={false}
                          onClick={() => void handleDeleteToken(tok)}
                          className="h-7 px-2 rounded-[6px] text-xs text-destructive border-destructive/40"
                        >
                          {tr("确认删除", "Confirm Delete")}
                        </Button>
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          sound={false}
                          onClick={() => setConfirmDeleteId(null)}
                          className="h-7 px-2 rounded-[6px] text-xs"
                        >
                          {tr("取消", "Cancel")}
                        </Button>
                      </div>
                    ) : (
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        sound={false}
                        onClick={() => {
                          setConfirmRotateId(null);
                          setConfirmDeleteId(tok.id);
                        }}
                        className="h-7 px-2 rounded-[6px] text-xs text-muted-foreground hover:text-destructive"
                      >
                        <Trash2 className="h-3 w-3" />
                        {tr("删除", "Delete")}
                      </Button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}

        {data.env_key_configured ? (
          <div className="flex items-center gap-2 text-[11px] text-muted-foreground">
            <KeyRound className="h-3.5 w-3.5 shrink-0" />
            <span>
              {tr(
                "当前仍兼容环境变量 GATEWAY_API_KEY 主密钥，现有服务无需立刻改动；建议逐步为不同客户端分发独立密钥。",
                "Legacy env GATEWAY_API_KEY remains active for existing clients; issue per-client keys for isolated metrics.",
              )}
            </span>
          </div>
        ) : null}
      </section>

      {/* Section 3: Quick Connect Snippets */}
      <section className="rounded-[10px] border border-border bg-card p-4 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold text-foreground">
              {tr("快速接入", "Quick Connect")}
            </h2>
            <p className="text-xs text-muted-foreground">
              {tr(
                "地址与密钥选好后直接复制命令测试；支持 OpenAI / Gemini / MiniMax / 小米 MiMo 4 种入站格式",
                "Pick an origin and key, then copy runnable commands across OpenAI, Gemini, MiniMax, and MiMo protocols.",
              )}
            </p>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {data.tokens.length > 0 ? (
              <Select
                value={snippetTokenId}
                onValueChange={(v) => void handleSnippetTokenSelect(v)}
                sound={false}
              >
                <SelectTrigger className="h-7 rounded-[7px] px-2.5 text-xs min-w-[160px]">
                  <SelectValue placeholder={tr("示例密钥", "Token")} />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__env__" className="text-xs">
                    {tr("变量占位 $GATEWAY_API_KEY", "Env placeholder $GATEWAY_API_KEY")}
                  </SelectItem>
                  {data.tokens
                    .filter((t) => t.enabled)
                    .map((t) => (
                      <SelectItem key={t.id} value={String(t.id)} className="text-xs">
                        {tr("代入密钥：", "Inject: ")}{t.name}
                      </SelectItem>
                    ))}
                </SelectContent>
              </Select>
            ) : null}
            <CopyButton
              value={`${activeBase}/v1`}
              showLabel
              sound={false}
              labels={{
                copy: `${activeBase}/v1`,
                copied: tr("已复制 Base URL", "Copied Base URL"),
              }}
              className="h-7 px-2.5 rounded-[7px] text-xs mono"
            />
          </div>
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
            <TabsTrigger value="realtime" className="text-xs px-2.5 py-1">
              Realtime WS
            </TabsTrigger>
          </TabsList>

          <TabsContent value="openai" className="mt-3">
            <div className="grid grid-cols-1 lg:grid-cols-2 gap-3">
              <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">
                    {tr("TTS 语音合成 (/v1/audio/speech)", "TTS Speech (/v1/audio/speech)")}
                  </span>
                  <CopyButton
                    value={curlOpenAiTts}
                    showLabel
                    sound={false}
                    labels={{ copy: tr("复制", "Copy"), copied: tr("已复制", "Copied") }}
                    className="h-7 px-2.5 rounded-[7px] text-xs"
                  />
                </div>
                <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                  {curlOpenAiTts}
                </pre>
              </div>

              <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">
                    {tr("STT 语音转写 (/v1/audio/transcriptions)", "STT Transcription (/v1/audio/transcriptions)")}
                  </span>
                  <CopyButton
                    value={curlOpenAiStt}
                    showLabel
                    sound={false}
                    labels={{ copy: tr("复制", "Copy"), copied: tr("已复制", "Copied") }}
                    className="h-7 px-2.5 rounded-[7px] text-xs"
                  />
                </div>
                <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                  {curlOpenAiStt}
                </pre>
              </div>
            </div>
          </TabsContent>

          <TabsContent value="gemini" className="mt-3">
            <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
              <div className="flex items-center justify-between">
                <span className="text-xs font-medium text-muted-foreground">
                  {tr(
                    "Gemini 原生 :generateContent（也支持 :streamGenerateContent?alt=sse）",
                    "Gemini Native :generateContent (also supports :streamGenerateContent?alt=sse)",
                  )}
                </span>
                <CopyButton
                  value={curlGeminiTts}
                  showLabel
                  sound={false}
                  labels={{ copy: tr("复制", "Copy"), copied: tr("已复制", "Copied") }}
                  className="h-7 px-2.5 rounded-[7px] text-xs"
                />
              </div>
              <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                {curlGeminiTts}
              </pre>
            </div>
          </TabsContent>

          <TabsContent value="minimax" className="mt-3">
            <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
              <div className="flex items-center justify-between">
                <span className="text-xs font-medium text-muted-foreground">
                  {tr(
                    "MiniMax 原生 /v1/t2a_v2（支持 stream: true Hex SSE）",
                    "MiniMax Native /v1/t2a_v2 (supports stream: true Hex SSE)",
                  )}
                </span>
                <CopyButton
                  value={curlMinimaxTts}
                  showLabel
                  sound={false}
                  labels={{ copy: tr("复制", "Copy"), copied: tr("已复制", "Copied") }}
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
                <span className="text-xs font-medium text-muted-foreground">
                  {tr(
                    "小米 MiMo /v1/chat/completions audio SSE 流式",
                    "Xiaomi MiMo /v1/chat/completions audio SSE stream",
                  )}
                </span>
                <CopyButton
                  value={curlMimoSse}
                  showLabel
                  sound={false}
                  labels={{ copy: tr("复制", "Copy"), copied: tr("已复制", "Copied") }}
                  className="h-7 px-2.5 rounded-[7px] text-xs"
                />
              </div>
              <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                {curlMimoSse}
              </pre>
            </div>
          </TabsContent>

          <TabsContent value="realtime" className="mt-3">
            <div className="grid grid-cols-1 lg:grid-cols-2 gap-3">
              <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">
                    {tr(
                      "全双工 Realtime (gpt-realtime-2.1-mini · 连接前多 Key 容灾)",
                      "Full-Duplex Realtime (gpt-realtime-2.1-mini · Pre-upgrade failover)",
                    )}
                  </span>
                  <CopyButton
                    value={curlRealtimeDuplex}
                    showLabel
                    sound={false}
                    labels={{ copy: tr("复制", "Copy"), copied: tr("已复制", "Copied") }}
                    className="h-7 px-2.5 rounded-[7px] text-xs"
                  />
                </div>
                <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                  {curlRealtimeDuplex}
                </pre>
              </div>

              <div className="rounded-[8px] border border-border bg-background p-3 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-muted-foreground">
                    {tr(
                      "实时流式转写 (intent=transcription · 子协议鉴权)",
                      "Realtime Transcription (intent=transcription · Subprotocol Auth)",
                    )}
                  </span>
                  <CopyButton
                    value={`${wsBase}/v1/realtime?intent=transcription`}
                    showLabel
                    sound={false}
                    labels={{ copy: tr("复制 URL", "Copy URL"), copied: tr("已复制", "Copied") }}
                    className="h-7 px-2.5 rounded-[7px] text-xs"
                  />
                </div>
                <pre className="mono text-[11px] text-foreground overflow-x-auto leading-relaxed">
                  {curlRealtimeTrans}
                </pre>
              </div>
            </div>
          </TabsContent>
        </Tabs>
      </section>

      {/* Section 4: Exposed Models & Prebuilt Voices Catalog */}
      <section className="rounded-[10px] border border-border bg-card p-4 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2.5">
            <div className="flex items-center gap-2">
              <h2 className="text-sm font-semibold text-foreground">
                {tr("可用模型与指定音色", "Models & Voices Catalog")}
              </h2>
              <span className="mono text-xs px-1.5 py-0.5 rounded bg-muted text-muted-foreground tabular">
                {catalogTab === "models" ? filteredModels.length : filteredVoices.length}
              </span>
            </div>

            <Tabs
              value={catalogTab}
              onValueChange={(v) => setCatalogTab(v as CatalogSubTab)}
              variant="segment"
              sound={false}
            >
              <TabsList className="h-7">
                <TabsTrigger value="models" className="text-xs px-2.5 py-0.5">
                  {tr("可用模型", "Models")} ({filteredModels.length})
                </TabsTrigger>
                <TabsTrigger value="voices" className="text-xs px-2.5 py-0.5">
                  {tr("指定音色", "Voices")} ({filteredVoices.length})
                </TabsTrigger>
              </TabsList>
            </Tabs>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <div className="w-48 sm:w-56">
              <Input
                placeholder={
                  catalogTab === "models"
                    ? tr("查找模型…", "Search models…")
                    : tr("查找音色 ID / 风格…", "Search voice ID / style…")
                }
                value={modelQuery}
                onChange={setModelQuery}
                classNames={{
                  field: "h-7 rounded-[7px] px-2.5 border-border bg-background",
                  input: "text-xs",
                }}
              />
            </div>
            <CopyButton
              value={catalogTab === "models" ? allModelIdsText : allVoiceIdsText}
              showLabel
              sound={false}
              labels={{
                copy:
                  catalogTab === "models"
                    ? tr("复制全部 ID", "Copy All IDs")
                    : tr("复制全部音色 ID", "Copy All Voice IDs"),
                copied: tr("已复制全部", "Copied All"),
              }}
              className="h-7 px-2.5 rounded-[7px] text-xs"
            />
          </div>
        </div>

        {/* Provider Filter Bar */}
        <div className="flex flex-wrap items-center gap-1.5">
          {catalogFilters.map((f) => {
            const active = providerFilter === f.id;
            return (
              <button
                key={f.id}
                type="button"
                onClick={() => setProviderFilter(f.id)}
                className={cn(
                  "h-7 px-2.5 rounded-[7px] border text-xs font-medium transition-colors cursor-pointer whitespace-nowrap",
                  active
                    ? "bg-foreground text-background border-foreground"
                    : "bg-background text-muted-foreground border-border hover:text-foreground hover:bg-muted/50",
                )}
              >
                {f.label}
              </button>
            );
          })}
        </div>

        {catalogTab === "models" ? (
          filteredModels.length === 0 ? (
            <div className="rounded-[8px] border border-dashed border-border py-6 text-center text-xs text-muted-foreground">
              {modelQuery.trim()
                ? tr(`没有匹配「${modelQuery}」的模型。`, `No models matching "${modelQuery}".`)
                : tr("当前筛选条件下暂无可用模型。", "No models in this filter.")}
            </div>
          ) : (
            <div className="rounded-[8px] border border-border bg-background divide-y divide-border">
              {filteredModels.map((m) => {
                const badge = protocolBadge[m.protocol] ?? {
                  short: m.protocol.toUpperCase(),
                  label: m.protocol,
                };
                const isDefault = defaultModelKeys.has(`${m.protocol}:${m.id}`);
                return (
                  <div
                    key={m.id}
                    className="px-3.5 py-2.5 flex items-center justify-between gap-3"
                  >
                    <div className="flex flex-wrap items-center gap-2 min-w-0">
                      <span className="mono text-[10px] px-1.5 py-0.5 rounded bg-muted text-foreground font-medium shrink-0">
                        {badge.short}
                      </span>
                      <span className="mono text-xs font-medium text-foreground truncate">
                        {m.id}
                      </span>
                      {isDefault ? (
                        <AnimatedBadge size="sm" status="success">
                          {tr("默认", "Default")}
                        </AnimatedBadge>
                      ) : null}
                      <div className="flex items-center gap-1 shrink-0">
                        {m.capabilities.map((cap) => (
                          <span
                            key={cap}
                            className="mono uppercase text-[10px] px-1 py-0.5 rounded border border-border text-muted-foreground"
                          >
                            {cap}
                          </span>
                        ))}
                      </div>
                      {m.note ? (
                        <span className="text-xs text-muted-foreground truncate">
                          {m.note}
                        </span>
                      ) : null}
                    </div>

                    <CopyButton
                      value={m.id}
                      sound={false}
                      labels={{ copy: tr("复制模型 ID", "Copy Model ID"), copied: tr("已复制", "Copied") }}
                      className="h-7 px-2 rounded-[6px] text-xs shrink-0"
                    />
                  </div>
                );
              })}
            </div>
          )
        ) : providerSummaries.length === 0 ? (
          <div className="rounded-[8px] border border-dashed border-border py-6 text-center text-xs text-muted-foreground">
            {tr("暂无供应商音色目录数据。", "No provider voice catalog loaded.")}
          </div>
        ) : filteredVoices.length === 0 ? (
          <div className="rounded-[8px] border border-dashed border-border py-6 text-center text-xs text-muted-foreground">
            {providerFilter === "group_alias"
              ? tr(
                  "路由组与别名沿用各成员通道音色，请切换具体供应商查看指定音色。",
                  "Route groups and aliases inherit member provider voices. Pick a provider filter to inspect voices.",
                )
              : modelQuery.trim()
                ? tr(`没有匹配「${modelQuery}」的音色。`, `No voices matching "${modelQuery}".`)
                : tr("当前筛选条件下暂无指定音色。", "No voices in this filter.")}
          </div>
        ) : (
          <div className="rounded-[8px] border border-border bg-background divide-y divide-border">
            {filteredVoices.map((v) => {
              const genderLabel = genderLabels[v.gender] ?? v.gender;
              return (
                <div
                  key={`${v.protocol}:${v.id}`}
                  className="px-3.5 py-2.5 flex items-center justify-between gap-3"
                >
                  <div className="flex flex-wrap items-center gap-2 min-w-0">
                    <span className="mono text-[10px] px-1.5 py-0.5 rounded bg-muted text-foreground font-medium shrink-0">
                      {v.providerShort}
                    </span>
                    <span className="mono text-xs font-medium text-foreground truncate">
                      {v.id}
                    </span>
                    {v.label && v.label !== v.id ? (
                      <span className="text-xs text-foreground/80 shrink-0">
                        {v.label}
                      </span>
                    ) : null}
                    {genderLabel ? (
                      <span className="text-[10px] px-1.5 py-0.5 rounded border border-border text-muted-foreground shrink-0">
                        {genderLabel}
                      </span>
                    ) : null}
                    {v.is_default ? (
                      <AnimatedBadge size="sm" status="success">
                        {tr("默认", "Default")}
                      </AnimatedBadge>
                    ) : null}
                    {v.note ? (
                      <span className="text-xs text-muted-foreground truncate">
                        {v.note}
                      </span>
                    ) : null}
                  </div>

                  <CopyButton
                    value={v.id}
                    sound={false}
                    labels={{ copy: tr("复制音色 ID", "Copy Voice ID"), copied: tr("已复制", "Copied") }}
                    className="h-7 px-2 rounded-[6px] text-xs shrink-0"
                  />
                </div>
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
}
