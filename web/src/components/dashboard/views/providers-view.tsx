"use client";

import {
  Activity,
  Pencil,
  Plus,
  RotateCcw,
  Trash2,
  X,
} from "lucide-react";
import { useEffect, useState, type FormEvent } from "react";
import { Alert, AlertDescription, AlertTitle } from "@/components/motion/alert";
import { AnimatedBadge } from "@/components/motion/animated-badge";
import { Button } from "@/components/motion/button/base";
import { StatefulButton, type ButtonState } from "@/components/motion/button/stateful";
import { Drawer } from "@/components/motion/drawer";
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
import { Switch } from "@/components/motion/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/motion/tabs";
import {
  api,
  type AdminSettings,
  type ChannelItem,
} from "@/lib/api";
import {
  GEMINI_FEMALE_VOICES,
  OPENAI_FEMALE_VOICES,
  PROVIDER_META,
  XIAOMI_MIMO_VOICES,
  type ProtocolKind,
  formatUsd,
} from "../types";

interface ProvidersViewProps {
  channels: ChannelItem[];
  settings: AdminSettings;
  month: string;
  pricingYear: number;
  addDrawerRequested: boolean;
  onAddDrawerConsumed: () => void;
  onDataChanged: () => Promise<void>;
  notify: (status: "success" | "error" | "info", title: string, description?: string) => void;
}

type ProviderTab = "all" | ProtocolKind | "defaults";
type SortableChannelItem = Omit<ChannelItem, "id"> & { id: string; numId: number };

const PROTOCOLS: ProtocolKind[] = ["gemini", "openai", "minimax", "xiaomi_mimo"];

const MIMO_BASE_PRESETS = [
  { label: "按量 api.xiaomimimo.com/v1", url: "https://api.xiaomimimo.com/v1" },
  { label: "Token Plan token-plan-cn.xiaomimimo.com/v1", url: "https://token-plan-cn.xiaomimimo.com/v1" },
];

function extractHostBadge(urlStr: string): string {
  const trimmed = urlStr.trim();
  if (!trimmed) return "";
  try {
    return new URL(trimmed).host;
  } catch {
    return trimmed.replace(/^https?:\/\//i, "").split("/")[0] ?? trimmed;
  }
}

function parseCapabilities(raw: string): { tts: boolean; stt: boolean } {
  const parts = raw
    .split(",")
    .map((s) => s.trim().toLowerCase())
    .filter(Boolean);
  if (parts.length === 0) return { tts: true, stt: true };
  return {
    tts: parts.includes("tts"),
    stt: parts.includes("stt"),
  };
}

function serializeCapabilities(tts: boolean, stt: boolean): string {
  const out: string[] = [];
  if (tts) out.push("tts");
  if (stt) out.push("stt");
  return out.length > 0 ? out.join(",") : "tts,stt";
}

function defaultSecretPlaceholder(proto: ProtocolKind): string {
  switch (proto) {
    case "gemini":
      return "AIza...";
    case "openai":
      return "sk-...";
    case "minimax":
      return "eyJ...";
    case "xiaomi_mimo":
      return "sk-... / MiMo Key";
  }
}

export function ProvidersView({
  channels,
  settings,
  month,
  pricingYear,
  addDrawerRequested,
  onAddDrawerConsumed,
  onDataChanged,
  notify,
}: ProvidersViewProps) {
  const [activeTab, setActiveTab] = useState<ProviderTab>("all");

  // Add / Edit Channel Drawer
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [editingId, setEditingId] = useState<number | null>(null);
  const [editingMasked, setEditingMasked] = useState("");
  const [formProtocol, setFormProtocol] = useState<ProtocolKind>("gemini");
  const [formName, setFormName] = useState("");
  const [formSecret, setFormSecret] = useState("");
  const [formApiBase, setFormApiBase] = useState("");
  const [formTtsModel, setFormTtsModel] = useState("");
  const [formSttModel, setFormSttModel] = useState("");
  const [formDefaultVoice, setFormDefaultVoice] = useState("");
  const [formCapTts, setFormCapTts] = useState(true);
  const [formCapStt, setFormCapStt] = useState(true);
  const [formLimit, setFormLimit] = useState("20");
  const [formEnabled, setFormEnabled] = useState(true);
  const [saveChannelState, setSaveChannelState] = useState<ButtonState>("idle");

  // Inline row actions
  const [probingId, setProbingId] = useState<number | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<number | null>(null);
  const [confirmLedgerReset, setConfirmLedgerReset] = useState(false);

  // Global defaults form (all 4 protocols)
  const [gemBase, setGemBase] = useState(settings.gemini_api_base);
  const [gemTts, setGemTts] = useState(settings.gemini_tts_model);
  const [gemStt, setGemStt] = useState(settings.gemini_stt_model);
  const [gemVoice, setGemVoice] = useState(settings.gemini_default_voice);

  const [oaiBase, setOaiBase] = useState(settings.openai_api_base);
  const [oaiTts, setOaiTts] = useState(settings.openai_tts_model);
  const [oaiStt, setOaiStt] = useState(settings.openai_stt_model);
  const [oaiVoice, setOaiVoice] = useState(settings.openai_default_voice);

  const [mmBase, setMmBase] = useState(settings.minimax_api_base);
  const [mmTts, setMmTts] = useState(settings.minimax_tts_model);
  const [mmStt, setMmStt] = useState(settings.minimax_stt_model);
  const [mmVoice, setMmVoice] = useState(settings.minimax_default_voice);

  const [mimoBase, setMimoBase] = useState(settings.xiaomi_mimo_api_base);
  const [mimoTts, setMimoTts] = useState(settings.xiaomi_mimo_tts_model);
  const [mimoStt, setMimoStt] = useState(settings.xiaomi_mimo_stt_model);
  const [mimoVoice, setMimoVoice] = useState(settings.xiaomi_mimo_default_voice);

  const [fallbackEnabled, setFallbackEnabled] = useState(settings.fallback_enabled);
  const [defaultsSaveState, setDefaultsSaveState] = useState<ButtonState>("idle");

  useEffect(() => {
    setGemBase(settings.gemini_api_base);
    setGemTts(settings.gemini_tts_model);
    setGemStt(settings.gemini_stt_model);
    setGemVoice(settings.gemini_default_voice);
    setOaiBase(settings.openai_api_base);
    setOaiTts(settings.openai_tts_model);
    setOaiStt(settings.openai_stt_model);
    setOaiVoice(settings.openai_default_voice);
    setMmBase(settings.minimax_api_base);
    setMmTts(settings.minimax_tts_model);
    setMmStt(settings.minimax_stt_model);
    setMmVoice(settings.minimax_default_voice);
    setMimoBase(settings.xiaomi_mimo_api_base);
    setMimoTts(settings.xiaomi_mimo_tts_model);
    setMimoStt(settings.xiaomi_mimo_stt_model);
    setMimoVoice(settings.xiaomi_mimo_default_voice);
    setFallbackEnabled(settings.fallback_enabled);
  }, [settings]);

  const applyProtocolDefaults = (proto: ProtocolKind, prevProto?: ProtocolKind) => {
    const nextMeta = PROVIDER_META[proto];
    const prevMeta = prevProto ? PROVIDER_META[prevProto] : null;
    if (!formApiBase.trim() || (prevMeta && formApiBase === prevMeta.defaultBase)) {
      setFormApiBase(nextMeta.defaultBase);
    }
    if (!formTtsModel.trim() || (prevMeta && formTtsModel === prevMeta.defaultTts)) {
      setFormTtsModel(nextMeta.defaultTts);
    }
    if (!formSttModel.trim() || (prevMeta && formSttModel === prevMeta.defaultStt)) {
      setFormSttModel(nextMeta.defaultStt);
    }
    if (!formDefaultVoice.trim() || (prevMeta && formDefaultVoice === prevMeta.defaultVoice)) {
      setFormDefaultVoice(nextMeta.defaultVoice);
    }
  };

  const openCreateDrawer = (initialProto?: ProtocolKind) => {
    const proto: ProtocolKind =
      initialProto ?? (PROTOCOLS.includes(activeTab as ProtocolKind) ? (activeTab as ProtocolKind) : "gemini");
    const meta = PROVIDER_META[proto];
    setEditingId(null);
    setEditingMasked("");
    setFormProtocol(proto);
    setFormName("");
    setFormSecret("");
    setFormApiBase(meta.defaultBase);
    setFormTtsModel(meta.defaultTts);
    setFormSttModel(meta.defaultStt);
    setFormDefaultVoice(meta.defaultVoice);
    setFormCapTts(true);
    setFormCapStt(true);
    setFormLimit(proto === "gemini" || proto === "openai" ? "20" : "0");
    setFormEnabled(true);
    setDrawerOpen(true);
  };

  const openEditDrawer = (item: ChannelItem) => {
    const caps = parseCapabilities(item.capabilities);
    setEditingId(item.id);
    setEditingMasked(item.masked_key);
    setFormProtocol(item.protocol);
    setFormName(item.name);
    setFormSecret("");
    setFormApiBase(item.api_base);
    setFormTtsModel(item.tts_model);
    setFormSttModel(item.stt_model);
    setFormDefaultVoice(item.default_voice);
    setFormCapTts(caps.tts);
    setFormCapStt(caps.stt);
    setFormLimit(String(item.monthly_limit_usd));
    setFormEnabled(item.enabled);
    setDrawerOpen(true);
  };

  useEffect(() => {
    if (addDrawerRequested) {
      openCreateDrawer();
      onAddDrawerConsumed();
    }
  }, [addDrawerRequested]);

  const handleProtocolChange = (nextProtoStr: string) => {
    const nextProto = nextProtoStr as ProtocolKind;
    const prevProto = formProtocol;
    setFormProtocol(nextProto);
    if (editingId === null) {
      applyProtocolDefaults(nextProto, prevProto);
    }
  };

  const handleReorder = async (
    filterProto: ProtocolKind | "all",
    nextSubset: SortableChannelItem[],
  ) => {
    try {
      let fullIds: number[];
      if (filterProto === "all") {
        fullIds = nextSubset.map((k) => k.numId);
      } else {
        const subsetIdsQueue = nextSubset.map((k) => k.numId);
        fullIds = channels.map((ch) =>
          ch.protocol === filterProto ? (subsetIdsQueue.shift() ?? ch.id) : ch.id,
        );
      }
      await api.reorderChannels(fullIds);
      notify("success", "通道优先级顺序已更新");
      await onDataChanged();
    } catch (err) {
      notify("error", "排序保存失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleToggleEnabled = async (item: ChannelItem, nextEnabled: boolean) => {
    try {
      await api.updateChannel(item.id, { enabled: nextEnabled });
      notify(
        "success",
        nextEnabled ? `已启用「${item.name}」` : `已禁用「${item.name}」`,
      );
      await onDataChanged();
    } catch (err) {
      notify("error", "状态更新失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleProbeChannel = async (item: ChannelItem) => {
    setProbingId(item.id);
    try {
      const res = await api.testChannel(item.id);
      if (res.ok) {
        notify(
          "success",
          `${item.name} 连通正常`,
          `${res.protocol} · ${res.target ?? ""} · ${res.latency_ms ?? 0} ms`,
        );
      } else {
        notify("error", `${item.name} 探测异常`, res.error);
      }
    } catch (err) {
      notify("error", `${item.name} 探测失败`, err instanceof Error ? err.message : undefined);
    } finally {
      setProbingId(null);
    }
  };

  const handleResetChannel = async (item: ChannelItem) => {
    try {
      await api.resetChannel(item.id, false);
      notify("success", `${item.name} 已恢复可用状态`, "保留本月已计费用，仅清除耗尽标记");
      await onDataChanged();
    } catch (err) {
      notify("error", "复位失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleDeleteChannel = async (item: ChannelItem) => {
    try {
      await api.deleteChannel(item.id);
      setConfirmDeleteId(null);
      notify("success", `已删除通道「${item.name}」`);
      await onDataChanged();
    } catch (err) {
      notify("error", "删除失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleSaveChannelSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const limitNum = Number(formLimit);
    if (!formName.trim() || !Number.isFinite(limitNum) || limitNum < 0) {
      notify("error", "请填写有效名称和月度封顶金额（USD >= 0，0 表示不封顶）");
      return;
    }
    if (!formCapTts && !formCapStt) {
      notify("error", "请至少启用 TTS 或 STT 中的一项能力");
      return;
    }
    if (editingId === null && !formSecret.trim()) {
      notify("error", `新建 ${PROVIDER_META[formProtocol].label} 通道必须填写 API Key`);
      return;
    }
    setSaveChannelState("loading");
    const capsStr = serializeCapabilities(formCapTts, formCapStt);
    try {
      if (editingId !== null) {
        await api.updateChannel(editingId, {
          name: formName.trim(),
          protocol: formProtocol,
          api_key: formSecret.trim() ? formSecret.trim() : undefined,
          api_base: formApiBase.trim(),
          tts_model: formTtsModel.trim(),
          stt_model: formSttModel.trim(),
          default_voice: formDefaultVoice.trim(),
          capabilities: capsStr,
          monthly_limit_usd: limitNum,
          enabled: formEnabled,
        });
        notify("success", `已更新通道「${formName.trim()}」`);
      } else {
        await api.createChannel({
          name: formName.trim(),
          protocol: formProtocol,
          api_key: formSecret.trim(),
          api_base: formApiBase.trim(),
          tts_model: formTtsModel.trim(),
          stt_model: formSttModel.trim(),
          default_voice: formDefaultVoice.trim(),
          capabilities: capsStr,
          monthly_limit_usd: limitNum,
          enabled: formEnabled,
        });
        notify("success", `已添加通道「${formName.trim()}」`);
      }
      setSaveChannelState("success");
      await onDataChanged();
      setTimeout(() => {
        setSaveChannelState("idle");
        setDrawerOpen(false);
      }, 320);
    } catch (err) {
      setSaveChannelState("error");
      notify("error", "保存失败", err instanceof Error ? err.message : undefined);
      setTimeout(() => setSaveChannelState("idle"), 1500);
    }
  };

  const handleToggleGlobalFallback = async (nextVal: boolean) => {
    setFallbackEnabled(nextVal);
    try {
      await api.updateSettings({ fallback_enabled: nextVal });
      notify("success", nextVal ? "已开启自动跨协议回退" : "已关闭自动回退");
      await onDataChanged();
    } catch (err) {
      setFallbackEnabled(!nextVal);
      notify("error", "更新回退开关失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleSaveDefaults = async (e: FormEvent) => {
    e.preventDefault();
    setDefaultsSaveState("loading");
    try {
      await api.updateSettings({
        gemini_api_base: gemBase.trim(),
        gemini_tts_model: gemTts.trim(),
        gemini_stt_model: gemStt.trim(),
        gemini_default_voice: gemVoice.trim(),
        openai_api_base: oaiBase.trim(),
        openai_tts_model: oaiTts.trim(),
        openai_stt_model: oaiStt.trim(),
        openai_default_voice: oaiVoice.trim(),
        minimax_api_base: mmBase.trim(),
        minimax_tts_model: mmTts.trim(),
        minimax_stt_model: mmStt.trim(),
        minimax_default_voice: mmVoice.trim(),
        xiaomi_mimo_api_base: mimoBase.trim(),
        xiaomi_mimo_tts_model: mimoTts.trim(),
        xiaomi_mimo_stt_model: mimoStt.trim(),
        xiaomi_mimo_default_voice: mimoVoice.trim(),
      });
      setDefaultsSaveState("success");
      notify("success", "全局协议默认参数已保存并生效");
      await onDataChanged();
    } catch (err) {
      setDefaultsSaveState("error");
      notify("error", "保存默认参数失败", err instanceof Error ? err.message : undefined);
    } finally {
      setTimeout(() => setDefaultsSaveState("idle"), 1400);
    }
  };

  const handleResetMonthLedger = async () => {
    try {
      const res = await api.resetLedger();
      setConfirmLedgerReset(false);
      notify("success", `已清空 ${res.month} 月度账本`);
      await onDataChanged();
    } catch (err) {
      notify("error", "账本重置失败", err instanceof Error ? err.message : undefined);
    }
  };

  const renderChannelPool = (filterProto: ProtocolKind | "all") => {
    const filtered =
      filterProto === "all"
        ? channels
        : channels.filter((c) => c.protocol === filterProto);

    const sortableItems: SortableChannelItem[] = filtered.map((c) => ({
      ...c,
      id: `ch-${c.id}`,
      numId: c.id,
    }));

    const title =
      filterProto === "all"
        ? "全部上游协议通道"
        : `${PROVIDER_META[filterProto].label} 通道`;
    const subtitle =
      filterProto === "all"
        ? "同协议内按从上到下优先级顺次调度，跨协议按默认链路自动回退；拖动手柄调整顺序"
        : PROVIDER_META[filterProto].desc;

    return (
      <section className="rounded-[10px] border border-border bg-card p-4 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold text-foreground">{title}</h2>
            <p className="text-xs text-muted-foreground">{subtitle}</p>
          </div>
          <Button
            variant="primary"
            size="sm"
            sound={false}
            onClick={() => openCreateDrawer(filterProto === "all" ? "gemini" : filterProto)}
            className="h-8 px-3 rounded-[8px] text-xs"
          >
            <Plus className="h-3.5 w-3.5" />
            添加通道
          </Button>
        </div>

        {sortableItems.length === 0 ? (
          <div className="rounded-[8px] border border-dashed border-border py-8 text-center text-xs text-muted-foreground">
            当前分类暂无配置通道，点击右上角「添加通道」即可接入。
          </div>
        ) : (
          <SortableList
            items={sortableItems}
            onItemsChange={(next) => void handleReorder(filterProto, next)}
            getItemLabel={(item) => item.name}
            label="上游通道优先级排序"
            labels={{
              reorder: "拖动或用上下方向键调整 {item} 优先级",
              undo: "撤销排序",
            }}
            className="max-w-none space-y-2"
          >
            {(listItems) => (
              <>
                <SortableListGroup aria-label="上游通道优先级排序">
                  {listItems.map((item, idx) => {
                    const raw = channels.find((c) => c.id === item.numId);
                    if (!raw) return null;
                    const meta = PROVIDER_META[raw.protocol];
                    const caps = parseCapabilities(raw.capabilities);
                    const hasCap = raw.monthly_limit_usd > 0;
                    const pct = hasCap
                      ? Math.min(100, (raw.spent_usd / raw.monthly_limit_usd) * 100)
                      : 100;
                    const hostBadge = extractHostBadge(raw.api_base);
                    const isDeleting = confirmDeleteId === raw.id;

                    return (
                      <SortableListItem
                        key={item.id}
                        id={item.id}
                        className="rounded-[10px] border border-border bg-background p-3 gap-2.5 flex-wrap sm:flex-nowrap"
                      >
                        <SortableListHandle className="h-8 w-8 rounded-[7px]" />
                        <SortableListItemContent className="space-y-2 basis-[calc(100%-3rem)] sm:basis-auto">
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                              <span className="mono text-[11px] px-1.5 py-0.5 rounded bg-muted text-muted-foreground">
                                #{idx + 1}
                              </span>
                              <span className="mono text-[11px] px-1.5 py-0.5 rounded bg-foreground/10 text-foreground font-medium">
                                {meta?.short ?? raw.protocol}
                              </span>
                              <span className="text-sm font-medium text-foreground truncate">
                                {raw.name}
                              </span>
                              <span className="mono text-xs text-muted-foreground">
                                {raw.masked_key}
                              </span>
                              {hostBadge ? (
                                <span className="mono text-[11px] px-1.5 py-0.5 rounded border border-border bg-card text-muted-foreground truncate max-w-[200px]">
                                  {hostBadge}
                                </span>
                              ) : null}
                              {caps.tts ? (
                                <span className="mono text-[10px] px-1.5 py-0.5 rounded border border-border text-muted-foreground">
                                  TTS
                                </span>
                              ) : null}
                              {caps.stt ? (
                                <span className="mono text-[10px] px-1.5 py-0.5 rounded border border-border text-muted-foreground">
                                  STT
                                </span>
                              ) : null}
                              {!raw.enabled ? (
                                <AnimatedBadge size="sm" status="neutral">
                                  已禁用
                                </AnimatedBadge>
                              ) : raw.exhausted ? (
                                <AnimatedBadge size="sm" status="danger">
                                  已耗尽
                                </AnimatedBadge>
                              ) : (
                                <AnimatedBadge size="sm" status="success">
                                  可用
                                </AnimatedBadge>
                              )}
                            </div>

                            <div className="flex items-center gap-2 shrink-0">
                              <span className="mono tabular text-xs text-foreground">
                                {hasCap
                                  ? `${formatUsd(raw.spent_usd)} / ${formatUsd(raw.monthly_limit_usd)}`
                                  : `${formatUsd(raw.spent_usd)} · 不限额 (${raw.requests} 次)`}
                              </span>
                              <Switch
                                checked={raw.enabled}
                                onCheckedChange={(v) => void handleToggleEnabled(raw, v)}
                                sound={false}
                                aria-label={`切换 ${raw.name} 启用状态`}
                              />
                            </div>
                          </div>

                          <div className="h-1.5 w-full rounded-full bg-muted overflow-hidden">
                            <div
                              className={
                                !raw.enabled
                                  ? "h-full rounded-full bg-muted-foreground/40"
                                  : raw.exhausted
                                    ? "h-full rounded-full bg-[var(--status-err-fg)]"
                                    : hasCap
                                      ? "h-full rounded-full bg-foreground"
                                      : "h-full rounded-full bg-[var(--status-ok-fg)]"
                              }
                              style={{ width: `${pct}%` }}
                            />
                          </div>

                          <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                            <span className="mono tabular truncate">
                              {raw.tts_model ? `TTS ${raw.tts_model}` : ""}
                              {raw.tts_model && raw.stt_model ? " · " : ""}
                              {raw.stt_model ? `STT ${raw.stt_model}` : ""}
                              {raw.default_voice ? ` · ${raw.default_voice}` : ""}
                            </span>
                            <div className="flex items-center gap-1.5 shrink-0">
                              <Button
                                type="button"
                                variant="outline"
                                size="sm"
                                sound={false}
                                disabled={probingId === raw.id}
                                onClick={() => void handleProbeChannel(raw)}
                                className="h-7 px-2 rounded-[6px] text-xs"
                              >
                                <Activity className="h-3 w-3" />
                                {probingId === raw.id ? "探测中…" : "测试"}
                              </Button>
                              {raw.exhausted ? (
                                <Button
                                  type="button"
                                  variant="outline"
                                  size="sm"
                                  sound={false}
                                  onClick={() => void handleResetChannel(raw)}
                                  className="h-7 px-2 rounded-[6px] text-xs"
                                >
                                  <RotateCcw className="h-3 w-3" />
                                  复位
                                </Button>
                              ) : null}
                              <Button
                                type="button"
                                variant="ghost"
                                size="sm"
                                sound={false}
                                onClick={() => openEditDrawer(raw)}
                                className="h-7 px-2 rounded-[6px] text-xs"
                              >
                                <Pencil className="h-3 w-3" />
                                编辑
                              </Button>
                              {isDeleting ? (
                                <div className="flex items-center gap-1">
                                  <Button
                                    type="button"
                                    variant="outline"
                                    size="sm"
                                    sound={false}
                                    onClick={() => void handleDeleteChannel(raw)}
                                    className="h-7 px-2 rounded-[6px] text-xs text-destructive border-destructive/40"
                                  >
                                    确认删除
                                  </Button>
                                  <Button
                                    type="button"
                                    variant="ghost"
                                    size="sm"
                                    sound={false}
                                    onClick={() => setConfirmDeleteId(null)}
                                    className="h-7 px-2 rounded-[6px] text-xs"
                                  >
                                    取消
                                  </Button>
                                </div>
                              ) : (
                                <Button
                                  type="button"
                                  variant="ghost"
                                  size="sm"
                                  sound={false}
                                  onClick={() => setConfirmDeleteId(raw.id)}
                                  className="h-7 px-2 rounded-[6px] text-xs text-muted-foreground hover:text-destructive"
                                >
                                  <Trash2 className="h-3 w-3" />
                                  删除
                                </Button>
                              )}
                            </div>
                          </div>
                        </SortableListItemContent>
                      </SortableListItem>
                    );
                  })}
                </SortableListGroup>
                <div className="flex justify-end pt-1">
                  <SortableListUndo className="h-7 px-2.5 text-xs rounded-[7px]" />
                </div>
              </>
            )}
          </SortableList>
        )}
      </section>
    );
  };

  return (
    <div className="space-y-5">
      <Tabs
        value={activeTab}
        onValueChange={(v) => setActiveTab(v as ProviderTab)}
        sound={false}
      >
        <TabsList className="h-9 flex-wrap">
          <TabsTrigger value="all" className="text-xs px-3 py-1.5">
            全部通道 ({channels.length})
          </TabsTrigger>
          <TabsTrigger value="gemini" className="text-xs px-3 py-1.5">
            Gemini ({channels.filter((c) => c.protocol === "gemini").length})
          </TabsTrigger>
          <TabsTrigger value="openai" className="text-xs px-3 py-1.5">
            OpenAI ({channels.filter((c) => c.protocol === "openai").length})
          </TabsTrigger>
          <TabsTrigger value="minimax" className="text-xs px-3 py-1.5">
            MiniMax ({channels.filter((c) => c.protocol === "minimax").length})
          </TabsTrigger>
          <TabsTrigger value="xiaomi_mimo" className="text-xs px-3 py-1.5">
            小米 MiMo ({channels.filter((c) => c.protocol === "xiaomi_mimo").length})
          </TabsTrigger>
          <TabsTrigger value="defaults" className="text-xs px-3 py-1.5">
            默认参数与账本
          </TabsTrigger>
        </TabsList>

        <TabsContent value="all" className="mt-4">
          {renderChannelPool("all")}
        </TabsContent>
        <TabsContent value="gemini" className="mt-4">
          {renderChannelPool("gemini")}
        </TabsContent>
        <TabsContent value="openai" className="mt-4">
          {renderChannelPool("openai")}
        </TabsContent>
        <TabsContent value="minimax" className="mt-4">
          {renderChannelPool("minimax")}
        </TabsContent>
        <TabsContent value="xiaomi_mimo" className="mt-4">
          {renderChannelPool("xiaomi_mimo")}
        </TabsContent>

        <TabsContent value="defaults" className="mt-4">
          <div className="grid grid-cols-1 lg:grid-cols-3 gap-4">
            <form
              onSubmit={handleSaveDefaults}
              className="lg:col-span-2 rounded-[10px] border border-border bg-card p-4 space-y-4"
            >
              <div className="flex flex-wrap items-center justify-between gap-2 pb-2 border-b border-border">
                <div>
                  <h2 className="text-sm font-semibold text-foreground">
                    全局协议默认参数与自动回退
                  </h2>
                  <p className="text-xs text-muted-foreground">
                    当单条通道未覆写模型/音色/Base URL 时，使用此处全局默认值
                  </p>
                </div>
                <Switch
                  checked={fallbackEnabled}
                  onCheckedChange={(v) => void handleToggleGlobalFallback(v)}
                  label={fallbackEnabled ? "已开启自动跨协议回退" : "已关闭自动回退"}
                  sound={false}
                  className="text-xs text-foreground"
                />
              </div>

              {/* Gemini Defaults */}
              <div className="space-y-2.5">
                <div className="text-xs font-medium text-foreground">Gemini 默认配置</div>
                <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                  <Input
                    label="API Base URL"
                    value={gemBase}
                    onChange={setGemBase}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                  <div className="space-y-1">
                    <label className="block text-xs text-muted-foreground">默认女声</label>
                    <Select value={gemVoice} onValueChange={setGemVoice} sound={false}>
                      <SelectTrigger className="h-9 rounded-[8px] text-xs mono">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {GEMINI_FEMALE_VOICES.map((v) => (
                          <SelectItem key={v.value} value={v.value} className="text-xs">
                            {v.value} · {v.note}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                  <Input
                    label="默认 TTS 模型"
                    value={gemTts}
                    onChange={setGemTts}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                  <Input
                    label="默认 STT 模型"
                    value={gemStt}
                    onChange={setGemStt}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                </div>
              </div>

              {/* OpenAI Defaults */}
              <div className="space-y-2.5 pt-2 border-t border-border">
                <div className="text-xs font-medium text-foreground">OpenAI / 兼容默认配置</div>
                <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                  <Input
                    label="API Base URL"
                    value={oaiBase}
                    onChange={setOaiBase}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                  <div className="space-y-1">
                    <label className="block text-xs text-muted-foreground">默认音色</label>
                    <Select value={oaiVoice} onValueChange={setOaiVoice} sound={false}>
                      <SelectTrigger className="h-9 rounded-[8px] text-xs mono">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {OPENAI_FEMALE_VOICES.map((v) => (
                          <SelectItem key={v.value} value={v.value} className="text-xs">
                            {v.value} · {v.note}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                  <Input
                    label="默认 TTS 模型"
                    value={oaiTts}
                    onChange={setOaiTts}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                  <Input
                    label="默认 STT 模型"
                    value={oaiStt}
                    onChange={setOaiStt}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                </div>
              </div>

              {/* MiniMax Defaults */}
              <div className="space-y-2.5 pt-2 border-t border-border">
                <div className="text-xs font-medium text-foreground">MiniMax 默认配置</div>
                <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                  <Input
                    label="API Base URL"
                    value={mmBase}
                    onChange={setMmBase}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                  <Input
                    label="默认音色 voice_id"
                    value={mmVoice}
                    onChange={setMmVoice}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                  <Input
                    label="默认 T2A 模型"
                    value={mmTts}
                    onChange={setMmTts}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                  <Input
                    label="默认 ASR 模型"
                    value={mmStt}
                    onChange={setMmStt}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                </div>
              </div>

              {/* Xiaomi MiMo Defaults */}
              <div className="space-y-2.5 pt-2 border-t border-border">
                <div className="text-xs font-medium text-foreground">小米 MiMo 默认配置</div>
                <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                  <Input
                    label="API Base URL"
                    value={mimoBase}
                    onChange={setMimoBase}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                  <div className="space-y-1">
                    <label className="block text-xs text-muted-foreground">默认女声</label>
                    <Select value={mimoVoice} onValueChange={setMimoVoice} sound={false}>
                      <SelectTrigger className="h-9 rounded-[8px] text-xs mono">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {XIAOMI_MIMO_VOICES.map((v) => (
                          <SelectItem key={v.value} value={v.value} className="text-xs">
                            {v.value} · {v.note}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                  <Input
                    label="默认 TTS 模型"
                    value={mimoTts}
                    onChange={setMimoTts}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                  <Input
                    label="默认 STT 模型"
                    value={mimoStt}
                    onChange={setMimoStt}
                    classNames={{
                      label: "text-xs text-muted-foreground mb-1",
                      field: "h-9 rounded-[8px] px-3 border-border bg-background",
                      input: "text-xs mono",
                    }}
                  />
                </div>
              </div>

              <div className="flex justify-end pt-2 border-t border-border">
                <StatefulButton
                  type="submit"
                  size="sm"
                  state={defaultsSaveState}
                  sound={false}
                  loadingText="保存中…"
                  successText="已生效"
                  errorText="保存失败"
                  className="h-8 px-4 rounded-[8px] text-xs"
                >
                  保存全部默认配置
                </StatefulButton>
              </div>
            </form>

            {/* Ledger Info & Month Reset */}
            <div className="rounded-[10px] border border-border bg-card p-4 flex flex-col justify-between gap-4">
              <div className="space-y-3">
                <h2 className="text-sm font-semibold text-foreground">月度账本规则</h2>
                <div className="rounded-[8px] border border-border bg-background p-3 space-y-2 text-xs">
                  <div className="flex items-center justify-between">
                    <span className="text-muted-foreground">当前统计周期</span>
                    <span className="mono font-medium text-foreground">{month} (UTC)</span>
                  </div>
                  <div className="flex items-center justify-between">
                    <span className="text-muted-foreground">适用 Gemini 定价表</span>
                    <span className="mono font-medium text-foreground">{pricingYear} 年费率</span>
                  </div>
                  <div className="flex items-center justify-between">
                    <span className="text-muted-foreground">统一通道数</span>
                    <span className="mono text-foreground">{channels.length} 条</span>
                  </div>
                  <div className="flex items-center justify-between">
                    <span className="text-muted-foreground">数据落盘</span>
                    <span className="mono text-foreground">SQLite WAL</span>
                  </div>
                </div>

                <Alert variant="info" className="rounded-[8px] border border-border">
                  <AlertTitle className="text-xs font-medium">跨月自动清零</AlertTitle>
                  <AlertDescription className="text-xs">
                    进入新的 UTC 自然月会自动开启新月度统计行；人工清零将同步重置全部通道本月已计费金额，请谨慎操作。
                  </AlertDescription>
                </Alert>
              </div>

              {confirmLedgerReset ? (
                <div className="flex items-center gap-2">
                  <Button
                    variant="outline"
                    size="sm"
                    sound={false}
                    onClick={() => void handleResetMonthLedger()}
                    className="flex-1 h-8 rounded-[8px] text-xs text-destructive border-destructive/40"
                  >
                    确认清零 {month}
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    sound={false}
                    onClick={() => setConfirmLedgerReset(false)}
                    className="h-8 px-3 rounded-[8px] text-xs"
                  >
                    取消
                  </Button>
                </div>
              ) : (
                <Button
                  variant="outline"
                  size="sm"
                  sound={false}
                  onClick={() => setConfirmLedgerReset(true)}
                  className="w-full h-8 rounded-[8px] text-xs"
                >
                  <RotateCcw className="h-3.5 w-3.5" />
                  重置本月账本 ({month})
                </Button>
              )}
            </div>
          </div>
        </TabsContent>
      </Tabs>

      {/* Unified Add / Edit Channel Drawer */}
      <Drawer
        open={drawerOpen}
        onOpenChange={setDrawerOpen}
        side="right"
        ariaLabel={editingId !== null ? `编辑通道 ${formName}` : "添加上游协议通道"}
        className="w-[460px] max-w-[92vw] p-0"
      >
        <form onSubmit={handleSaveChannelSubmit} className="flex h-full flex-col">
          <div className="flex items-center justify-between px-5 py-4 border-b border-border">
            <div>
              <h3 className="text-sm font-semibold text-foreground">
                {editingId !== null
                  ? `编辑通道 · ${formName}`
                  : "添加上游协议通道"}
              </h3>
              <p className="text-xs text-muted-foreground mt-0.5">
                明文 Key 仅单向写入 SQLite，接口始终仅返回末尾 4 位掩码
              </p>
            </div>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              sound={false}
              aria-label="关闭抽屉"
              onClick={() => setDrawerOpen(false)}
              className="h-8 w-8 rounded-[8px]"
            >
              <X className="h-4 w-4" />
            </Button>
          </div>

          <div className="flex-1 overflow-y-auto px-5 py-4 space-y-4">
            <div className="space-y-1">
              <label className="block text-xs font-medium text-muted-foreground">
                上游协议类型
              </label>
              <Select
                value={formProtocol}
                onValueChange={handleProtocolChange}
                sound={false}
              >
                <SelectTrigger className="h-9 rounded-[8px] text-xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {PROTOCOLS.map((p) => (
                    <SelectItem key={p} value={p} className="text-xs">
                      {PROVIDER_META[p].label} ({PROVIDER_META[p].short})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <Input
              label="通道名称"
              placeholder={`例如 ${formProtocol === "xiaomi_mimo" ? "mimo-main" : formProtocol === "openai" ? "oai-primary" : formProtocol === "minimax" ? "mm-cn" : "ultra"}`}
              value={formName}
              onChange={setFormName}
              classNames={{
                label: "text-xs font-medium text-muted-foreground mb-1",
                field: "h-9 rounded-[8px] px-3 border-border bg-background",
                input: "text-xs mono",
              }}
            />

            <Input
              label={
                editingId !== null
                  ? `API Key（留空保留 ${editingMasked}）`
                  : `${PROVIDER_META[formProtocol].label} API Key`
              }
              type="password"
              placeholder={defaultSecretPlaceholder(formProtocol)}
              value={formSecret}
              onChange={setFormSecret}
              classNames={{
                label: "text-xs font-medium text-muted-foreground mb-1",
                field: "h-9 rounded-[8px] px-3 border-border bg-background",
                input: "text-xs mono",
              }}
            />

            <div className="space-y-1.5">
              <Input
                label="API Base URL（可选，留空沿用全局）"
                placeholder={PROVIDER_META[formProtocol].defaultBase}
                value={formApiBase}
                onChange={setFormApiBase}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-9 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              {formProtocol === "xiaomi_mimo" ? (
                <div className="flex flex-wrap items-center gap-1.5">
                  {MIMO_BASE_PRESETS.map((preset) => (
                    <button
                      key={preset.url}
                      type="button"
                      onClick={() => setFormApiBase(preset.url)}
                      className="text-[11px] mono px-2 py-0.5 rounded border border-border bg-background hover:bg-muted text-muted-foreground hover:text-foreground transition-colors cursor-pointer"
                    >
                      {preset.label}
                    </button>
                  ))}
                </div>
              ) : null}
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <Input
                label="通道默认 TTS 模型"
                placeholder={PROVIDER_META[formProtocol].defaultTts}
                value={formTtsModel}
                onChange={setFormTtsModel}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-9 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              <Input
                label="通道默认 STT 模型"
                placeholder={PROVIDER_META[formProtocol].defaultStt}
                value={formSttModel}
                onChange={setFormSttModel}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-9 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
            </div>

            <Input
              label="通道默认音色（可选）"
              placeholder={PROVIDER_META[formProtocol].defaultVoice}
              value={formDefaultVoice}
              onChange={setFormDefaultVoice}
              classNames={{
                label: "text-xs font-medium text-muted-foreground mb-1",
                field: "h-9 rounded-[8px] px-3 border-border bg-background",
                input: "text-xs mono",
              }}
            />

            <div className="space-y-1.5">
              <div className="text-xs font-medium text-muted-foreground">支持能力</div>
              <div className="flex items-center gap-4">
                <label className="inline-flex items-center gap-1.5 text-xs text-foreground cursor-pointer">
                  <input
                    type="checkbox"
                    checked={formCapTts}
                    onChange={(e) => setFormCapTts(e.target.checked)}
                    className="h-3.5 w-3.5 rounded border-border accent-foreground"
                  />
                  TTS 语音合成
                </label>
                <label className="inline-flex items-center gap-1.5 text-xs text-foreground cursor-pointer">
                  <input
                    type="checkbox"
                    checked={formCapStt}
                    onChange={(e) => setFormCapStt(e.target.checked)}
                    className="h-3.5 w-3.5 rounded border-border accent-foreground"
                  />
                  STT 语音识别
                </label>
              </div>
            </div>

            <Input
              label="月度封顶额度 (USD，0 = 不设月度封顶)"
              type="number"
              step="0.5"
              min="0"
              value={formLimit}
              onChange={setFormLimit}
              classNames={{
                label: "text-xs font-medium text-muted-foreground mb-1",
                field: "h-9 rounded-[8px] px-3 border-border bg-background",
                input: "text-xs mono tabular",
              }}
            />

            <div className="pt-1">
              <Switch
                checked={formEnabled}
                onCheckedChange={setFormEnabled}
                label={formEnabled ? "加入路由调度池" : "暂时禁用（保留历史账本）"}
                sound={false}
                className="text-xs text-foreground"
              />
            </div>
          </div>

          <div className="px-5 py-3.5 border-t border-border flex items-center justify-end gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              sound={false}
              onClick={() => setDrawerOpen(false)}
              className="h-8 px-3 rounded-[8px] text-xs"
            >
              取消
            </Button>
            <StatefulButton
              type="submit"
              size="sm"
              state={saveChannelState}
              sound={false}
              loadingText="保存中…"
              successText="已保存"
              errorText="保存失败"
              className="h-8 px-4 rounded-[8px] text-xs"
            >
              {editingId !== null ? "保存修改" : "确认添加"}
            </StatefulButton>
          </div>
        </form>
      </Drawer>
    </div>
  );
}
