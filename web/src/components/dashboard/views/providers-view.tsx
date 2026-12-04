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
  type GeminiKeyItem,
  type OpenAiKeyItem,
} from "@/lib/api";
import { OPENAI_FEMALE_VOICES, formatUsd } from "../types";

interface ProvidersViewProps {
  keys: GeminiKeyItem[];
  openaiKeys: OpenAiKeyItem[];
  settings: AdminSettings;
  month: string;
  pricingYear: number;
  addDrawerRequested: boolean;
  onAddDrawerConsumed: () => void;
  onDataChanged: () => Promise<void>;
  notify: (status: "success" | "error" | "info", title: string, description?: string) => void;
}

type ProviderTab = "gemini" | "openai" | "minimax";
type KeyPoolKind = "gemini" | "openai";
type SortableGeminiItem = Omit<GeminiKeyItem, "id"> & { id: string; numId: number };
type SortableOpenAiItem = Omit<OpenAiKeyItem, "id"> & { id: string; numId: number };

export function ProvidersView({
  keys,
  openaiKeys,
  settings,
  month,
  pricingYear,
  addDrawerRequested,
  onAddDrawerConsumed,
  onDataChanged,
  notify,
}: ProvidersViewProps) {
  const [providerTab, setProviderTab] = useState<ProviderTab>("gemini");

  // Priority-ordered pools
  const [orderedGemini, setOrderedGemini] = useState<SortableGeminiItem[]>([]);
  const [orderedOpenAi, setOrderedOpenAi] = useState<SortableOpenAiItem[]>([]);
  const [probingTag, setProbingTag] = useState<string | null>(null);
  const [confirmDeleteTag, setConfirmDeleteTag] = useState<string | null>(null);

  // Add / Edit drawer state (shared between Gemini & OpenAI)
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [drawerKind, setDrawerKind] = useState<KeyPoolKind>("gemini");
  const [editingId, setEditingId] = useState<number | null>(null);
  const [editingMasked, setEditingMasked] = useState("");
  const [formName, setFormName] = useState("");
  const [formSecret, setFormSecret] = useState("");
  const [formApiBase, setFormApiBase] = useState("");
  const [formLimit, setFormLimit] = useState("38.0");
  const [formEnabled, setFormEnabled] = useState(true);
  const [saveKeyState, setSaveKeyState] = useState<ButtonState>("idle");

  // OpenAI defaults card state
  const [oaiBase, setOaiBase] = useState(settings.openai_api_base);
  const [oaiTtsModel, setOaiTtsModel] = useState(settings.openai_tts_model);
  const [oaiSttModel, setOaiSttModel] = useState(settings.openai_stt_model);
  const [oaiVoice, setOaiVoice] = useState(settings.openai_default_voice);
  const [oaiSaveState, setOaiSaveState] = useState<ButtonState>("idle");

  // MiniMax card state
  const [mmBase, setMmBase] = useState(settings.minimax_api_base);
  const [mmSttModel, setMmSttModel] = useState(settings.minimax_stt_model);
  const [mmTtsModel, setMmTtsModel] = useState(settings.minimax_tts_model);
  const [mmVoice, setMmVoice] = useState(settings.minimax_default_voice);
  const [mmNewKey, setMmNewKey] = useState("");
  const [fallbackEnabled, setFallbackEnabled] = useState(settings.fallback_enabled);
  const [mmSaveState, setMmSaveState] = useState<ButtonState>("idle");
  const [mmTestState, setMmTestState] = useState<ButtonState>("idle");
  const [confirmLedgerReset, setConfirmLedgerReset] = useState(false);

  useEffect(() => {
    setOrderedGemini(keys.map((k) => ({ ...k, numId: k.id, id: String(k.id) })));
  }, [keys]);

  useEffect(() => {
    setOrderedOpenAi(openaiKeys.map((k) => ({ ...k, numId: k.id, id: String(k.id) })));
  }, [openaiKeys]);

  useEffect(() => {
    setOaiBase(settings.openai_api_base);
    setOaiTtsModel(settings.openai_tts_model);
    setOaiSttModel(settings.openai_stt_model);
    setOaiVoice(settings.openai_default_voice);
    setMmBase(settings.minimax_api_base);
    setMmSttModel(settings.minimax_stt_model);
    setMmTtsModel(settings.minimax_tts_model);
    setMmVoice(settings.minimax_default_voice);
    setFallbackEnabled(settings.fallback_enabled);
  }, [settings]);

  useEffect(() => {
    if (addDrawerRequested) {
      openCreateDrawer(providerTab === "openai" ? "openai" : "gemini");
      onAddDrawerConsumed();
    }
  }, [addDrawerRequested, onAddDrawerConsumed, providerTab]);

  function openCreateDrawer(kind: KeyPoolKind) {
    setDrawerKind(kind);
    setEditingId(null);
    setEditingMasked("");
    setFormName("");
    setFormSecret("");
    setFormApiBase("");
    setFormLimit(kind === "openai" ? "20.0" : "10.0");
    setFormEnabled(true);
    setSaveKeyState("idle");
    setDrawerOpen(true);
  }

  function openEditDrawer(kind: KeyPoolKind, k: GeminiKeyItem | OpenAiKeyItem) {
    setDrawerKind(kind);
    setEditingId(k.id);
    setEditingMasked(k.masked_key);
    setFormName(k.name);
    setFormSecret("");
    setFormApiBase("api_base" in k ? k.api_base : "");
    setFormLimit(String(k.monthly_limit_usd));
    setFormEnabled(k.enabled);
    setSaveKeyState("idle");
    setDrawerOpen(true);
  }

  const handleReorder = async <T extends { numId: number }>(
    kind: KeyPoolKind,
    next: T[],
  ) => {
    if (kind === "gemini") {
      setOrderedGemini(next as unknown as SortableGeminiItem[]);
    } else {
      setOrderedOpenAi(next as unknown as SortableOpenAiItem[]);
    }
    try {
      const ids = next.map((k) => k.numId);
      if (kind === "gemini") {
        await api.reorderKeys(ids);
      } else {
        await api.reorderOpenAiKeys(ids);
      }
      notify("success", "优先级已更新", "新顺序将在下一通请求立即生效");
      await onDataChanged();
    } catch (err) {
      notify("error", "排序保存失败", err instanceof Error ? err.message : undefined);
      await onDataChanged();
    }
  };

  const handleToggleEnabled = async (
    kind: KeyPoolKind,
    id: number,
    name: string,
    nextEnabled: boolean,
  ) => {
    try {
      if (kind === "gemini") {
        await api.updateKey(id, { enabled: nextEnabled });
      } else {
        await api.updateOpenAiKey(id, { enabled: nextEnabled });
      }
      notify("info", `${name} 已${nextEnabled ? "启用" : "停用"}`);
      await onDataChanged();
    } catch (err) {
      notify("error", "状态切换失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleProbeKey = async (kind: KeyPoolKind, id: number, name: string) => {
    const tag = `${kind}-${id}`;
    setProbingTag(tag);
    try {
      if (kind === "gemini") {
        const res = await api.testKey(id);
        if (res.ok) {
          notify("success", `${name} 连通正常`, `${res.model} · ${res.latency_ms} ms`);
        } else {
          notify("error", `${name} 探测异常`, res.error);
        }
      } else {
        const res = await api.testOpenAiKey(id);
        if (res.ok) {
          notify("success", `${name} 连通正常`, `${res.base} · ${res.latency_ms} ms`);
        } else {
          notify("error", `${name} 探测异常`, res.error);
        }
      }
    } catch (err) {
      notify("error", `${name} 探测失败`, err instanceof Error ? err.message : undefined);
    } finally {
      setProbingTag(null);
    }
  };

  const handleResetKey = async (kind: KeyPoolKind, id: number, name: string) => {
    try {
      if (kind === "gemini") {
        await api.resetKey(id, false);
      } else {
        await api.resetOpenAiKey(id, false);
      }
      notify("success", `${name} 已恢复可用状态`, "保留本月已计费用，仅清除耗尽标记");
      await onDataChanged();
    } catch (err) {
      notify("error", "复位失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleDeleteKey = async (kind: KeyPoolKind, id: number, name: string) => {
    try {
      if (kind === "gemini") {
        await api.deleteKey(id);
      } else {
        await api.deleteOpenAiKey(id);
      }
      setConfirmDeleteTag(null);
      notify("success", `已删除 Key「${name}」`);
      await onDataChanged();
    } catch (err) {
      notify("error", "删除失败", err instanceof Error ? err.message : undefined);
    }
  };

  const handleSaveKeySubmit = async (e: FormEvent) => {
    e.preventDefault();
    const limitNum = Number(formLimit);
    if (!formName.trim() || !Number.isFinite(limitNum) || limitNum < 0) {
      notify("error", "请填写有效名称和月度额度上限（USD >= 0）");
      return;
    }
    if (editingId === null && !formSecret.trim()) {
      notify(
        "error",
        drawerKind === "openai"
          ? "新建 Key 必须填写 OpenAI API Key"
          : "新建 Key 必须填写 Gemini API Key",
      );
      return;
    }
    setSaveKeyState("loading");
    try {
      if (drawerKind === "gemini") {
        if (editingId !== null) {
          await api.updateKey(editingId, {
            name: formName.trim(),
            api_key: formSecret.trim() ? formSecret.trim() : undefined,
            monthly_limit_usd: limitNum,
            enabled: formEnabled,
          });
          notify("success", `已更新 Gemini Key「${formName.trim()}」`);
        } else {
          await api.createKey({
            name: formName.trim(),
            api_key: formSecret.trim(),
            monthly_limit_usd: limitNum,
            enabled: formEnabled,
          });
          notify("success", `已添加 Gemini Key「${formName.trim()}」`);
        }
      } else if (editingId !== null) {
        await api.updateOpenAiKey(editingId, {
          name: formName.trim(),
          api_key: formSecret.trim() ? formSecret.trim() : undefined,
          api_base: formApiBase.trim(),
          monthly_limit_usd: limitNum,
          enabled: formEnabled,
        });
        notify("success", `已更新 OpenAI Key「${formName.trim()}」`);
      } else {
        await api.createOpenAiKey({
          name: formName.trim(),
          api_key: formSecret.trim(),
          api_base: formApiBase.trim(),
          monthly_limit_usd: limitNum,
          enabled: formEnabled,
        });
        notify("success", `已添加 OpenAI Key「${formName.trim()}」`);
      }
      setSaveKeyState("success");
      setDrawerOpen(false);
      await onDataChanged();
    } catch (err) {
      setSaveKeyState("error");
      notify("error", "保存失败", err instanceof Error ? err.message : undefined);
      setTimeout(() => setSaveKeyState("idle"), 1600);
    }
  };

  const handleSaveOpenAiDefaults = async (e: FormEvent) => {
    e.preventDefault();
    setOaiSaveState("loading");
    try {
      await api.updateSettings({
        openai_api_base: oaiBase,
        openai_tts_model: oaiTtsModel,
        openai_stt_model: oaiSttModel,
        openai_default_voice: oaiVoice,
      });
      setOaiSaveState("success");
      notify("success", "OpenAI 全局默认配置已热更新");
      await onDataChanged();
      setTimeout(() => setOaiSaveState("idle"), 1500);
    } catch (err) {
      setOaiSaveState("error");
      notify("error", "保存失败", err instanceof Error ? err.message : undefined);
      setTimeout(() => setOaiSaveState("idle"), 1600);
    }
  };

  const handleSaveMinimax = async (e: FormEvent) => {
    e.preventDefault();
    setMmSaveState("loading");
    try {
      await api.updateSettings({
        minimax_api_base: mmBase,
        minimax_stt_model: mmSttModel,
        minimax_tts_model: mmTtsModel,
        minimax_default_voice: mmVoice,
        minimax_api_key: mmNewKey.trim() ? mmNewKey.trim() : undefined,
        fallback_enabled: fallbackEnabled,
      });
      setMmNewKey("");
      setMmSaveState("success");
      notify("success", "MiniMax 配置已热更新");
      await onDataChanged();
      setTimeout(() => setMmSaveState("idle"), 1500);
    } catch (err) {
      setMmSaveState("error");
      notify("error", "保存失败", err instanceof Error ? err.message : undefined);
      setTimeout(() => setMmSaveState("idle"), 1600);
    }
  };

  const handleTestMinimax = async () => {
    setMmTestState("loading");
    try {
      const res = await api.testMinimax();
      if (res.ok) {
        setMmTestState("success");
        notify("success", "MiniMax 连通正常", `${res.model} · ${res.latency_ms} ms`);
      } else {
        setMmTestState("error");
        notify("error", "MiniMax 探测失败", res.error);
      }
    } catch (err) {
      setMmTestState("error");
      notify("error", "MiniMax 请求异常", err instanceof Error ? err.message : undefined);
    } finally {
      setTimeout(() => setMmTestState("idle"), 1600);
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

  const renderKeyPoolCard = <T extends SortableGeminiItem & { api_base?: string }>(
    kind: KeyPoolKind,
    title: string,
    subtitle: string,
    items: T[],
    emptyLabel: string,
  ) => (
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
          onClick={() => openCreateDrawer(kind)}
          className="h-8 px-3 rounded-[8px] text-xs"
        >
          <Plus className="h-3.5 w-3.5" />
          添加 Key
        </Button>
      </div>

      {items.length === 0 ? (
        <div className="rounded-[8px] border border-dashed border-border py-8 text-center text-xs text-muted-foreground">
          {emptyLabel}
        </div>
      ) : (
        <SortableList
          items={items}
          onItemsChange={(next) => void handleReorder(kind, next)}
          getItemLabel={(item) => item.name}
          label={`${title} 优先级列表`}
          labels={{
            reorder: "拖动或用上下方向键调整 {item} 优先级",
            undo: "撤销排序",
          }}
          className="max-w-none space-y-2"
        >
          {(listItems) => (
            <>
              <SortableListGroup aria-label={`${title} 优先级列表`}>
                {listItems.map((item, idx) => {
                  const pct =
                    item.monthly_limit_usd > 0
                      ? Math.min(100, (item.spent_usd / item.monthly_limit_usd) * 100)
                      : 0;
                  const tag = `${kind}-${item.numId}`;
                  const isDeleting = confirmDeleteTag === tag;
                  const rawKey =
                    kind === "gemini"
                      ? keys.find((k) => k.id === item.numId)
                      : openaiKeys.find((k) => k.id === item.numId);
                  return (
                    <SortableListItem
                      key={item.id}
                      id={item.id}
                      className="rounded-[10px] border border-border bg-background p-3 gap-2.5 flex-wrap sm:flex-nowrap"
                    >
                      <SortableListHandle className="h-8 w-8 rounded-[7px]" />
                      <SortableListItemContent className="space-y-1.5 basis-[calc(100%-3rem)] sm:basis-auto">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="flex flex-wrap items-center gap-2 min-w-0">
                            <span className="mono text-[11px] px-1.5 py-0.5 rounded bg-muted text-muted-foreground">
                              #{idx + 1}
                            </span>
                            <span className="text-sm font-medium text-foreground">
                              {item.name}
                            </span>
                            <span className="mono text-xs text-muted-foreground">
                              {item.masked_key}
                            </span>
                            {kind === "openai" && item.api_base ? (
                              <span
                                className="mono text-[11px] px-1.5 py-0.5 rounded border border-border text-muted-foreground truncate max-w-[200px]"
                                title={item.api_base}
                              >
                                {item.api_base}
                              </span>
                            ) : null}
                            {!item.enabled ? (
                              <AnimatedBadge size="sm" status="neutral">
                                已停用
                              </AnimatedBadge>
                            ) : item.exhausted ? (
                              <AnimatedBadge size="sm" status="danger">
                                本月已耗尽
                              </AnimatedBadge>
                            ) : (
                              <AnimatedBadge size="sm" status="success">
                                活跃
                              </AnimatedBadge>
                            )}
                          </div>

                          <div className="flex items-center gap-2 mono tabular text-xs text-foreground">
                            <span>{formatUsd(item.spent_usd)}</span>
                            <span className="text-muted-foreground">/</span>
                            <span className="text-muted-foreground">
                              {formatUsd(item.monthly_limit_usd)}
                            </span>
                            <span className="text-[11px] text-muted-foreground ml-1">
                              ({item.requests} 次)
                            </span>
                          </div>
                        </div>

                        <div className="h-1.5 w-full rounded-full bg-muted overflow-hidden">
                          <div
                            className="h-full rounded-full bg-foreground transition-all"
                            style={{ width: `${pct}%` }}
                          />
                        </div>
                      </SortableListItemContent>

                      <div className="flex w-full sm:w-auto items-center justify-end gap-1.5 shrink-0 pt-1 sm:pt-0">
                        <Switch
                          checked={item.enabled}
                          onCheckedChange={(checked) =>
                            handleToggleEnabled(kind, item.numId, item.name, checked)
                          }
                          ariaLabel={`启用 ${item.name}`}
                          sound={false}
                        />
                        <Button
                          variant="outline"
                          size="sm"
                          sound={false}
                          disabled={probingTag === tag}
                          onClick={() => handleProbeKey(kind, item.numId, item.name)}
                          className="h-8 px-2.5 rounded-[7px] text-xs whitespace-nowrap shrink-0"
                        >
                          <Activity className="h-3.5 w-3.5" />
                          {probingTag === tag ? "测试中" : "测试"}
                        </Button>
                        {item.exhausted ? (
                          <Button
                            variant="outline"
                            size="sm"
                            sound={false}
                            onClick={() => handleResetKey(kind, item.numId, item.name)}
                            className="h-8 px-2.5 rounded-[7px] text-xs whitespace-nowrap shrink-0"
                          >
                            <RotateCcw className="h-3.5 w-3.5" />
                            复位
                          </Button>
                        ) : null}
                        <Button
                          variant="ghost"
                          size="icon"
                          sound={false}
                          aria-label={`编辑 ${item.name}`}
                          onClick={() => rawKey && openEditDrawer(kind, rawKey)}
                          className="h-8 w-8 rounded-[7px]"
                        >
                          <Pencil className="h-3.5 w-3.5" />
                        </Button>
                        {isDeleting ? (
                          <div className="flex items-center gap-1">
                            <Button
                              variant="outline"
                              size="sm"
                              sound={false}
                              onClick={() => handleDeleteKey(kind, item.numId, item.name)}
                              className="h-8 px-2 rounded-[7px] text-xs text-destructive border-destructive/40 whitespace-nowrap shrink-0"
                            >
                              确认删除
                            </Button>
                            <Button
                              variant="ghost"
                              size="sm"
                              sound={false}
                              onClick={() => setConfirmDeleteTag(null)}
                              className="h-8 px-2 rounded-[7px] text-xs whitespace-nowrap shrink-0"
                            >
                              取消
                            </Button>
                          </div>
                        ) : (
                          <Button
                            variant="ghost"
                            size="icon"
                            sound={false}
                            aria-label={`删除 ${item.name}`}
                            onClick={() => setConfirmDeleteTag(tag)}
                            className="h-8 w-8 rounded-[7px] text-muted-foreground hover:text-destructive"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </Button>
                        )}
                      </div>
                    </SortableListItem>
                  );
                })}
              </SortableListGroup>
              <SortableListUndo />
            </>
          )}
        </SortableList>
      )}
    </section>
  );

  return (
    <div className="space-y-4">
      <Tabs
        value={providerTab}
        onValueChange={(v) => setProviderTab(v as ProviderTab)}
        variant="segment"
        sound={false}
      >
        <TabsList className="h-9">
          <TabsTrigger value="gemini" className="text-xs px-3">
            Gemini 池 ({keys.length})
          </TabsTrigger>
          <TabsTrigger value="openai" className="text-xs px-3">
            OpenAI 池 ({openaiKeys.length})
          </TabsTrigger>
          <TabsTrigger value="minimax" className="text-xs px-3">
            MiniMax &amp; 账本
          </TabsTrigger>
        </TabsList>

        <TabsContent value="gemini" className="space-y-5">
          {renderKeyPoolCard(
            "gemini",
            "Gemini Key 优先级池",
            "按从上到下顺序优先扣费，单 Key 达到月度 USD 限额或余额耗尽时自动切换到下一个 Key（支持拖拽与方向键排序）",
            orderedGemini,
            "当前没有配置任何 Gemini Key，点击「添加 Key」开始配置。",
          )}
        </TabsContent>

        <TabsContent value="openai" className="space-y-5">
          <form
            onSubmit={handleSaveOpenAiDefaults}
            className="rounded-[10px] border border-border bg-card p-4 space-y-4"
          >
            <div>
              <h2 className="text-sm font-semibold text-foreground">
                OpenAI 兼容全局默认参数
              </h2>
              <p className="text-xs text-muted-foreground">
                支持官方 <code className="mono">api.openai.com/v1</code> 或 NewAPI / OneAPI 中转地址；单 Key 可独立覆盖 Base URL
              </p>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3.5">
              <Input
                label="全局 OpenAI Base URL"
                value={oaiBase}
                onChange={setOaiBase}
                placeholder="https://api.openai.com/v1"
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-9 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              <Input
                label="TTS 默认模型"
                value={oaiTtsModel}
                onChange={setOaiTtsModel}
                placeholder="gpt-4o-mini-tts"
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-9 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              <Input
                label="STT 默认模型"
                value={oaiSttModel}
                onChange={setOaiSttModel}
                placeholder="gpt-4o-mini-transcribe"
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-9 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
              <div className="space-y-1">
                <div className="text-xs font-medium text-muted-foreground">
                  默认女声音色
                </div>
                <Select value={oaiVoice} onValueChange={setOaiVoice}>
                  <SelectTrigger className="h-9 rounded-[8px] px-3 text-xs">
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
            </div>

            <div className="flex justify-end pt-1">
              <StatefulButton
                type="submit"
                size="sm"
                state={oaiSaveState}
                sound={false}
                loadingText="保存中…"
                successText="已生效"
                errorText="保存失败"
                className="h-8 px-3.5 rounded-[8px] text-xs"
              >
                保存全局默认配置
              </StatefulButton>
            </div>
          </form>

          {renderKeyPoolCard(
            "openai",
            "OpenAI Key 优先级池",
            "按优先级调度，支持单 Key 自定义 api_base（留空继承全局 Base URL）、月度预估消费上限与连通性探测",
            orderedOpenAi,
            "当前没有配置任何 OpenAI Key，点击「添加 Key」接入官方或兼容中转接口。",
          )}
        </TabsContent>

        <TabsContent value="minimax" className="space-y-5">
          <div className="grid grid-cols-1 lg:grid-cols-3 gap-4">
            <form
              onSubmit={handleSaveMinimax}
              className="lg:col-span-2 rounded-[10px] border border-border bg-card p-4 space-y-4"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h2 className="text-sm font-semibold text-foreground">
                    MiniMax 通道配置
                  </h2>
                  <p className="text-xs text-muted-foreground">
                    按全局通道顺序自动切换或响应 <code className="mono">speech-* / asr-*</code> 显式点名直连
                  </p>
                </div>
                <Switch
                  checked={fallbackEnabled}
                  onCheckedChange={setFallbackEnabled}
                  label={fallbackEnabled ? "允许跨通道自动回退" : "已关闭自动回退"}
                  sound={false}
                  className="text-xs text-muted-foreground"
                />
              </div>

              <div className="grid grid-cols-1 sm:grid-cols-2 gap-3.5">
                <Input
                  label="API Base URL"
                  value={mmBase}
                  onChange={setMmBase}
                  classNames={{
                    label: "text-xs font-medium text-muted-foreground mb-1",
                    field: "h-9 rounded-[8px] px-3 border-border bg-background",
                    input: "text-xs mono",
                  }}
                />
                <Input
                  label={`API Key（当前：${settings.minimax_configured ? settings.minimax_masked_key : "未配置"}）`}
                  type="password"
                  placeholder="留空则保持现有 Key 不变"
                  value={mmNewKey}
                  onChange={setMmNewKey}
                  classNames={{
                    label: "text-xs font-medium text-muted-foreground mb-1",
                    field: "h-9 rounded-[8px] px-3 border-border bg-background",
                    input: "text-xs mono",
                  }}
                />
                <Input
                  label="TTS 默认模型"
                  value={mmTtsModel}
                  onChange={setMmTtsModel}
                  classNames={{
                    label: "text-xs font-medium text-muted-foreground mb-1",
                    field: "h-9 rounded-[8px] px-3 border-border bg-background",
                    input: "text-xs mono",
                  }}
                />
                <Input
                  label="STT 默认模型"
                  value={mmSttModel}
                  onChange={setMmSttModel}
                  classNames={{
                    label: "text-xs font-medium text-muted-foreground mb-1",
                    field: "h-9 rounded-[8px] px-3 border-border bg-background",
                    input: "text-xs mono",
                  }}
                />
                <Input
                  label="默认兜底音色"
                  value={mmVoice}
                  onChange={setMmVoice}
                  classNames={{
                    label: "text-xs font-medium text-muted-foreground mb-1",
                    field: "h-9 rounded-[8px] px-3 border-border bg-background",
                    input: "text-xs mono",
                  }}
                />
              </div>

              <div className="flex flex-wrap items-center justify-end gap-2 pt-1">
                <StatefulButton
                  type="button"
                  variant="outline"
                  size="sm"
                  state={mmTestState}
                  sound={false}
                  loadingText="探测中…"
                  successText="连通正常"
                  errorText="探测失败"
                  onClick={handleTestMinimax}
                  className="h-8 px-3 rounded-[8px] text-xs"
                >
                  测试 MiniMax 连通
                </StatefulButton>
                <StatefulButton
                  type="submit"
                  size="sm"
                  state={mmSaveState}
                  sound={false}
                  loadingText="保存中…"
                  successText="已生效"
                  errorText="保存失败"
                  className="h-8 px-3.5 rounded-[8px] text-xs"
                >
                  保存配置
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
                    <span className="text-muted-foreground">数据落盘</span>
                    <span className="mono text-foreground">SQLite WAL</span>
                  </div>
                </div>

                <Alert variant="info" className="rounded-[8px] border border-border">
                  <AlertTitle className="text-xs font-medium">跨月自动清零</AlertTitle>
                  <AlertDescription className="text-xs">
                    进入新的 UTC 自然月会自动开启新月度统计行；人工清零将同步重置 Gemini 与 OpenAI 本月累计。
                  </AlertDescription>
                </Alert>
              </div>

              {confirmLedgerReset ? (
                <div className="flex items-center gap-2">
                  <Button
                    variant="outline"
                    size="sm"
                    sound={false}
                    onClick={handleResetMonthLedger}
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
                  重置本月账本
                </Button>
              )}
            </div>
          </div>
        </TabsContent>
      </Tabs>

      {/* Add / Edit Key Drawer */}
      <Drawer
        open={drawerOpen}
        onOpenChange={setDrawerOpen}
        side="right"
        ariaLabel={
          drawerKind === "openai"
            ? editingId !== null
              ? "编辑 OpenAI Key"
              : "添加 OpenAI Key"
            : editingId !== null
              ? "编辑 Gemini Key"
              : "添加 Gemini Key"
        }
        className="w-[420px] max-w-[92vw] p-0"
      >
        <form onSubmit={handleSaveKeySubmit} className="flex h-full flex-col">
          <div className="flex items-center justify-between px-5 py-4 border-b border-border">
            <div>
              <h3 className="text-sm font-semibold text-foreground">
                {drawerKind === "openai"
                  ? editingId !== null
                    ? `编辑 OpenAI Key · ${formName}`
                    : "添加 OpenAI / 兼容 Key"
                  : editingId !== null
                    ? `编辑 Gemini Key · ${formName}`
                    : "添加 Gemini API Key"}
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
            <Input
              label="Key 别名"
              placeholder={drawerKind === "openai" ? "例如 official / newapi" : "例如 ultra / pro"}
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
                  : drawerKind === "openai"
                    ? "OpenAI API Key"
                    : "Gemini API Key"
              }
              type="password"
              placeholder={drawerKind === "openai" ? "sk-..." : "AIza..."}
              value={formSecret}
              onChange={setFormSecret}
              classNames={{
                label: "text-xs font-medium text-muted-foreground mb-1",
                field: "h-9 rounded-[8px] px-3 border-border bg-background",
                input: "text-xs mono",
              }}
            />

            {drawerKind === "openai" ? (
              <Input
                label="独立 API Base URL（可选）"
                placeholder="留空使用全局 OpenAI Base URL"
                value={formApiBase}
                onChange={setFormApiBase}
                classNames={{
                  label: "text-xs font-medium text-muted-foreground mb-1",
                  field: "h-9 rounded-[8px] px-3 border-border bg-background",
                  input: "text-xs mono",
                }}
              />
            ) : null}

            <Input
              label="月度封顶额度 (USD)"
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
              state={saveKeyState}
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
