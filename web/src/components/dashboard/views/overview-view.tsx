"use client";

import { ArrowRight, Plus } from "lucide-react";
import { useState } from "react";
import { BarChart } from "@/components/charts/bar-chart";
import { StatusBar, type StatusBarDatum } from "@/components/charts/status-bar";
import { AnimatedBadge } from "@/components/motion/animated-badge";
import { Button } from "@/components/motion/button/base";
import { DigitSwap } from "@/components/motion/digit-swap";
import { Tabs, TabsList, TabsTrigger } from "@/components/motion/tabs";
import type { OverviewData, RequestLogItem } from "@/lib/api";
import { useAppI18n } from "@/lib/app-i18n";
import { cn } from "@/lib/utils";
import { getProviderMeta, type TabId, formatTs, formatUsd } from "../types";

interface OverviewViewProps {
  data: OverviewData;
  onNavigate: (tab: TabId) => void;
  onSelectLog: (log: RequestLogItem) => void;
  onOpenAddKey: () => void;
}

export function OverviewView({
  data,
  onNavigate,
  onSelectLog,
  onOpenAddKey,
}: OverviewViewProps) {
  const { lang, tr } = useAppI18n();
  const providerMeta = getProviderMeta(lang);
  const [chartMetric, setChartMetric] = useState<"cost" | "requests">("cost");

  const healthStatuses = [
    { id: "operational", label: tr("正常", "Healthy"), color: "var(--status-ok-fg)" },
    { id: "degraded", label: tr("429 / 回退", "429 / Fallback"), color: "var(--status-warn-fg)" },
    { id: "outage", label: tr("异常", "Error"), color: "var(--status-err-fg)" },
    { id: "unknown", label: tr("无流量", "No traffic"), color: "var(--muted-foreground)" },
  ];

  const geminiSpent = data.month_spent_usd ?? 0;
  const openaiSpent = data.openai_month_spent_usd ?? 0;
  const mimoSpent = data.xiaomi_mimo_month_spent_usd ?? 0;
  const combinedSpentUsd = geminiSpent + openaiSpent + mimoSpent;
  const combinedLimitUsd =
    (data.month_limit_usd ?? 0) +
    (data.openai_month_limit_usd ?? 0) +
    (data.xiaomi_mimo_month_limit_usd ?? 0);
  const poolParts: string[] = [];
  if ((data.total_keys ?? 0) > 0 || geminiSpent > 0) {
    poolParts.push(`Gemini ${formatUsd(geminiSpent)}`);
  }
  if ((data.openai_total_keys ?? 0) > 0 || openaiSpent > 0) {
    poolParts.push(`OpenAI ${formatUsd(openaiSpent)}`);
  }
  if ((data.xiaomi_mimo_total_keys ?? 0) > 0 || mimoSpent > 0) {
    poolParts.push(`MiMo ${formatUsd(mimoSpent)}`);
  }
  const budgetPct =
    combinedLimitUsd > 0
      ? Math.min(100, (combinedSpentUsd / combinedLimitUsd) * 100)
      : 0;

  const categories = data.daily_series.map((d) => d.day.slice(5));
  const barSeries =
    chartMetric === "cost"
      ? [
          {
            id: "spent",
            name: tr("总计费消耗 (USD)", "Total Spend (USD)"),
            color: "var(--chart-bar)",
            values: data.daily_series.map((d) => d.spent_usd),
          },
        ]
      : [
          {
            id: "gemini",
            name: tr("Gemini 请求", "Gemini Requests"),
            color: "var(--chart-bar)",
            values: data.daily_series.map((d) => d.gemini_requests),
          },
          {
            id: "minimax",
            name: "MiniMax",
            color: "var(--chart-warn)",
            values: data.daily_series.map((d) => d.minimax_requests),
          },
          {
            id: "openai",
            name: tr("OpenAI 请求", "OpenAI Requests"),
            color: "var(--status-ok-fg)",
            values: data.daily_series.map((d) => d.openai_requests ?? 0),
          },
          {
            id: "xiaomi_mimo",
            name: tr("小米 MiMo", "Xiaomi MiMo"),
            color: "var(--status-warn-fg)",
            values: data.daily_series.map((d) => d.xiaomi_mimo_requests ?? 0),
          },
        ];

  const statusData: StatusBarDatum[] = data.daily_series.map((d) => {
    let status = "unknown";
    if (d.requests > 0) {
      if (d.errors > 0 && d.errors >= d.requests) {
        status = "outage";
      } else if (d.errors > 0 || d.rate_limits > 0 || d.fallbacks > 0) {
        status = "degraded";
      } else {
        status = "operational";
      }
    }
    return {
      id: d.day,
      label: d.day,
      status,
      description:
        d.requests === 0
          ? tr("当日无调用", "No requests")
          : tr(
              `${d.requests} 次请求 · 429: ${d.rate_limits} · 回退: ${d.fallbacks} · 失败: ${d.errors}`,
              `${d.requests} reqs · 429: ${d.rate_limits} · Fallback: ${d.fallbacks} · Errors: ${d.errors}`,
            ),
    };
  });

  return (
    <div className="space-y-5">
      {/* KPI Row */}
      <section className="grid grid-cols-1 sm:grid-cols-2 xl:grid-cols-4 gap-3.5">
        <div className="rounded-[10px] border border-border bg-card p-4">
          <div className="text-xs text-muted-foreground">
            {tr(`本月额度消耗 (${data.month})`, `Monthly Spend (${data.month})`)}
          </div>
          <div className="mt-1.5 flex items-baseline gap-1.5 tabular">
            <DigitSwap
              value={formatUsd(combinedSpentUsd)}
              className="text-2xl font-semibold tracking-tight text-foreground"
            />
            <span className="text-xs text-muted-foreground mono">
              / {formatUsd(combinedLimitUsd)}
            </span>
          </div>
          <div className="mt-3 h-1.5 w-full rounded-full bg-muted overflow-hidden">
            <div
              className={cn(
                "h-full rounded-full transition-all duration-300",
                budgetPct >= 90 ? "bg-[var(--status-err-fg)]" : "bg-foreground",
              )}
              style={{ width: `${budgetPct}%` }}
            />
          </div>
          <div className="mt-1.5 text-[11px] text-muted-foreground tabular truncate">
            {poolParts.length > 0
              ? poolParts.join(" · ")
              : tr(
                  `已用 ${budgetPct.toFixed(1)}% · ${data.pricing_year} 费率生效`,
                  `Used ${budgetPct.toFixed(1)}% · ${data.pricing_year} pricing`,
                )}
          </div>
        </div>

        <div className="rounded-[10px] border border-border bg-card p-4">
          <div className="text-xs text-muted-foreground">
            {tr("24h 调用量", "24h Requests")}
          </div>
          <div className="mt-1.5 flex items-baseline gap-2 tabular">
            <DigitSwap
              value={data.calls_24h}
              className="text-2xl font-semibold tracking-tight text-foreground"
            />
            <span className="text-xs text-muted-foreground">{tr("次", "calls")}</span>
          </div>
          <div className="mt-4 flex items-center gap-2.5 text-xs text-muted-foreground mono tabular">
            <span>TTS {data.tts_24h}</span>
            <span>·</span>
            <span>STT {data.stt_24h}</span>
            <span>·</span>
            <span>RT {data.realtime_24h ?? 0}</span>
          </div>
        </div>

        <div className="rounded-[10px] border border-border bg-card p-4">
          <div className="text-xs text-muted-foreground">
            {tr("24h P95 延迟", "24h P95 Latency")}
          </div>
          <div className="mt-1.5 flex items-baseline gap-1.5 tabular">
            <DigitSwap
              value={data.p95_latency_ms}
              className="text-2xl font-semibold tracking-tight text-foreground"
            />
            <span className="text-xs text-muted-foreground mono">ms</span>
          </div>
          <div className="mt-4 text-xs text-muted-foreground truncate mono">
            {data.gemini_tts_model}
          </div>
        </div>

        <div className="rounded-[10px] border border-border bg-card p-4">
          <div className="text-xs text-muted-foreground">
            {tr("24h 回退 & 限流", "24h Fallback & 429")}
          </div>
          <div className="mt-1.5 flex items-baseline gap-2 tabular">
            <DigitSwap
              value={`${(data.fallback_rate * 100).toFixed(1)}%`}
              className="text-2xl font-semibold tracking-tight text-foreground"
            />
            <span className="text-xs text-muted-foreground">
              {tr("回退率", "fallback")}
            </span>
          </div>
          <div className="mt-4 flex items-center gap-3 text-xs text-muted-foreground mono tabular">
            <span>429: {data.rate_limits_24h}</span>
            <span>·</span>
            <span>
              {tr("失败", "Errors")}: {data.errors_24h}
            </span>
          </div>
        </div>
      </section>

      {/* Main Chart + Channel Health */}
      <section className="grid grid-cols-1 lg:grid-cols-3 gap-4">
        <div className="lg:col-span-2 rounded-[10px] border border-border bg-card p-4 flex flex-col justify-between">
          <div className="flex flex-wrap items-center justify-between gap-2 mb-3">
            <div>
              <h2 className="text-sm font-semibold text-foreground">
                {tr("14 天趋势", "14-Day Trend")}
              </h2>
              <p className="text-xs text-muted-foreground">
                {tr(
                  "按 UTC 自然日统计每日消费与路由分布",
                  "Daily UTC spend and routing distribution",
                )}
              </p>
            </div>
            <Tabs
              value={chartMetric}
              onValueChange={(v) => setChartMetric(v as "cost" | "requests")}
              variant="segment"
              sound={false}
            >
              <TabsList className="h-8">
                <TabsTrigger value="cost" className="text-xs px-2.5 py-1">
                  {tr("费用 USD", "Spend USD")}
                </TabsTrigger>
                <TabsTrigger value="requests" className="text-xs px-2.5 py-1">
                  {tr("请求数", "Requests")}
                </TabsTrigger>
              </TabsList>
            </Tabs>
          </div>

          <BarChart
            series={barSeries}
            categories={categories}
            layout={chartMetric === "requests" ? "stacked" : "grouped"}
            label={tr("14 天趋势图", "14-Day Trend Chart")}
            formatValue={(v) =>
              chartMetric === "cost"
                ? `$${v.toFixed(4)}`
                : tr(`${v} 次`, `${v} reqs`)
            }
            formatTick={(v) => (chartMetric === "cost" ? `$${v.toFixed(2)}` : `${v}`)}
            labels={{
              total: tr("合计", "Total"),
              noData: tr("暂无数据", "No data"),
            }}
          />
        </div>

        {/* Channel Health Card */}
        <div className="rounded-[10px] border border-border bg-card p-4 flex flex-col justify-between gap-4">
          <div className="space-y-3">
            <div className="flex items-center justify-between gap-2">
              <h2 className="text-sm font-semibold text-foreground">
                {tr("通道与健康度", "Channels & Health")}
              </h2>
              <Button
                variant="outline"
                size="sm"
                sound={false}
                onClick={onOpenAddKey}
                className="h-7 px-2.5 rounded-[7px] text-xs"
              >
                <Plus className="h-3.5 w-3.5" />
                {tr("添加通道", "Add Channel")}
              </Button>
            </div>

            <StatusBar
              data={statusData}
              statuses={healthStatuses}
              label={tr("近 14 日服务状态", "14-Day Service Status")}
              className="space-y-2"
            />

            <div className="pt-2 space-y-2.5 border-t border-border">
              <div className="flex flex-wrap items-center justify-between gap-1.5 text-xs">
                <span className="text-muted-foreground">
                  {tr("默认链路", "Default Chain")}
                </span>
                <div className="flex flex-wrap items-center gap-1 mono text-[11px]">
                  {(data.routing_order?.length
                    ? data.routing_order
                    : ["gemini", "minimax", "openai", "xiaomi_mimo"]
                  ).map((p, idx) => (
                    <span key={p} className="inline-flex items-center gap-1">
                      {idx > 0 ? <span className="text-muted-foreground">→</span> : null}
                      <span className="px-1.5 py-0.5 rounded bg-muted text-foreground">
                        {providerMeta[p as keyof typeof providerMeta]?.short ?? p}
                      </span>
                    </span>
                  ))}
                </div>
              </div>

              {(data.channels ?? []).length === 0 ? (
                <p className="text-xs text-muted-foreground py-1">
                  {tr(
                    "尚未配置任何上游协议通道。",
                    "No upstream channels configured yet.",
                  )}
                </p>
              ) : (
                data.channels.map((ch) => {
                  const hasCap = ch.monthly_limit_usd > 0;
                  const pct = hasCap
                    ? Math.min(100, (ch.spent_usd / ch.monthly_limit_usd) * 100)
                    : 100;
                  const meta = providerMeta[ch.protocol];
                  return (
                    <div key={ch.id} className="space-y-1">
                      <div className="flex items-center justify-between gap-2 text-xs">
                        <div className="flex items-center gap-1.5 min-w-0">
                          <span className="mono text-[10px] px-1 py-0.5 rounded bg-muted text-muted-foreground shrink-0">
                            {meta?.short ?? ch.protocol}
                          </span>
                          <span className="font-medium text-foreground truncate">
                            {ch.name}
                          </span>
                          <span className="mono text-[11px] text-muted-foreground truncate">
                            {ch.masked_key}
                          </span>
                        </div>
                        <span className="mono tabular text-[11px] text-muted-foreground shrink-0">
                          {hasCap
                            ? `${formatUsd(ch.spent_usd)} / ${formatUsd(ch.monthly_limit_usd)}`
                            : `${formatUsd(ch.spent_usd)} · ${tr("无封顶", "Uncapped")} (${ch.requests})`}
                        </span>
                      </div>
                      <div className="h-1.5 w-full rounded-full bg-muted overflow-hidden">
                        <div
                          className={cn(
                            "h-full rounded-full",
                            !ch.enabled
                              ? "bg-muted-foreground/40"
                              : ch.exhausted
                                ? "bg-[var(--status-err-fg)]"
                                : hasCap
                                  ? "bg-foreground"
                                  : "bg-[var(--status-ok-fg)]",
                          )}
                          style={{ width: `${pct}%` }}
                        />
                      </div>
                    </div>
                  );
                })
              )}

              <div className="pt-2 border-t border-border flex items-center justify-between text-xs">
                <span className="text-muted-foreground">
                  {tr("自动跨协议回退", "Cross-Protocol Fallback")}
                </span>
                <AnimatedBadge
                  size="sm"
                  status={
                    (data.total_active_channels ?? 0) === 0
                      ? "neutral"
                      : data.fallback_enabled
                        ? "success"
                        : "warning"
                  }
                >
                  {(data.total_active_channels ?? 0) === 0
                    ? tr("无可用通道", "No Active Channels")
                    : data.fallback_enabled
                      ? tr(
                          `就绪 (${data.total_active_channels}/${data.total_channels})`,
                          `Ready (${data.total_active_channels}/${data.total_channels})`,
                        )
                      : tr("已暂停", "Paused")}
                </AnimatedBadge>
              </div>
            </div>
          </div>

          <button
            type="button"
            onClick={() => onNavigate("providers")}
            className="inline-flex items-center justify-between w-full px-3 h-8 rounded-[8px] border border-border bg-background hover:bg-muted/60 text-xs text-foreground transition-colors cursor-pointer"
          >
            <span>{tr("管理优先级与额度上限", "Manage Priority & Caps")}</span>
            <ArrowRight className="h-3.5 w-3.5 text-muted-foreground" />
          </button>
        </div>
      </section>

      {/* Recent Requests */}
      <section className="rounded-[10px] border border-border bg-card overflow-hidden">
        <div className="flex items-center justify-between px-4 py-3 border-b border-border">
          <div>
            <h2 className="text-sm font-semibold text-foreground">
              {tr("最近调用", "Recent Requests")}
            </h2>
            <p className="text-xs text-muted-foreground">
              {tr(
                "点击任意记录查看完整路由决策轨迹",
                "Click any row to inspect the full routing trace",
              )}
            </p>
          </div>
          <Button
            variant="ghost"
            size="sm"
            sound={false}
            onClick={() => onNavigate("logs")}
            className="h-8 px-2.5 rounded-[8px] text-xs"
          >
            {tr("全部流水", "View All")}
            <ArrowRight className="h-3.5 w-3.5" />
          </Button>
        </div>

        {data.recent_logs.length === 0 ? (
          <div className="px-4 py-8 text-center text-xs text-muted-foreground">
            {tr(
              "暂无调用记录。去「供应商 Provider」试听台合成一条语音，即可实时看到请求记录。",
              "No requests yet. Synthesize a clip in Providers sandbox to see live telemetry.",
            )}
          </div>
        ) : (
          <div className="divide-y divide-border">
            {data.recent_logs.map((log) => (
              <button
                key={log.id}
                type="button"
                onClick={() => onSelectLog(log)}
                className="w-full px-4 py-2.5 flex items-center justify-between gap-3 text-left hover:bg-muted/50 transition-colors cursor-pointer"
              >
                <div className="flex items-center gap-3 min-w-0">
                  <span className="mono text-[11px] uppercase px-1.5 py-0.5 rounded bg-muted text-foreground shrink-0">
                    {log.kind}
                  </span>
                  <div className="min-w-0">
                    <div className="text-xs font-medium text-foreground mono truncate">
                      {log.provider}
                      {log.resolved_model ? ` · ${log.resolved_model}` : ""}
                      {log.voice ? ` · ${log.voice}` : ""}
                    </div>
                    <div className="text-[11px] text-muted-foreground mono">
                      {formatTs(log.ts)}
                    </div>
                  </div>
                </div>

                <div className="flex items-center gap-3 shrink-0">
                  {log.fallback_used ? (
                    <AnimatedBadge size="sm" status="warning">
                      {tr("回退", "Fallback")}
                    </AnimatedBadge>
                  ) : log.status_code >= 400 ? (
                    <AnimatedBadge size="sm" status="danger">
                      {log.status_code}
                    </AnimatedBadge>
                  ) : (
                    <AnimatedBadge size="sm" status="success">
                      {log.status_code === 101 ? "101 WS" : "200"}
                    </AnimatedBadge>
                  )}
                  <span className="mono tabular text-xs text-muted-foreground w-14 text-right">
                    {log.latency_ms}ms
                  </span>
                  <span className="mono tabular text-xs text-foreground w-16 text-right">
                    {formatUsd(log.cost_usd, 4)}
                  </span>
                </div>
              </button>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
