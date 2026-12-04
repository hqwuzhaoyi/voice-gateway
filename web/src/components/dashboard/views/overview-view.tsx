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
import { cn } from "@/lib/utils";
import { PROVIDER_META, type TabId, formatTs, formatUsd } from "../types";

interface OverviewViewProps {
  data: OverviewData;
  onNavigate: (tab: TabId) => void;
  onSelectLog: (log: RequestLogItem) => void;
  onOpenAddKey: () => void;
}

const HEALTH_STATUSES = [
  { id: "operational", label: "正常", color: "var(--status-ok-fg)" },
  { id: "degraded", label: "429 / 回退", color: "var(--status-warn-fg)" },
  { id: "outage", label: "异常", color: "var(--status-err-fg)" },
  { id: "unknown", label: "无流量", color: "var(--muted-foreground)" },
];

export function OverviewView({
  data,
  onNavigate,
  onSelectLog,
  onOpenAddKey,
}: OverviewViewProps) {
  const [chartMetric, setChartMetric] = useState<"cost" | "requests">("cost");

  const combinedSpentUsd = data.month_spent_usd + (data.openai_month_spent_usd ?? 0);
  const combinedLimitUsd = data.month_limit_usd + (data.openai_month_limit_usd ?? 0);
  const hasOpenAiPool = (data.openai_total_keys ?? 0) > 0;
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
            name: hasOpenAiPool ? "总计费消耗 (USD)" : "Gemini 消耗 (USD)",
            color: "var(--chart-bar)",
            values: data.daily_series.map((d) => d.spent_usd),
          },
        ]
      : [
          {
            id: "gemini",
            name: "Gemini 请求",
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
            name: "OpenAI 请求",
            color: "var(--status-ok-fg)",
            values: data.daily_series.map((d) => d.openai_requests ?? 0),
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
          ? "当日无调用"
          : `${d.requests} 次请求 · 429: ${d.rate_limits} · 回退: ${d.fallbacks} · 失败: ${d.errors}`,
    };
  });

  return (
    <div className="space-y-5">
      {/* KPI Row */}
      <section className="grid grid-cols-1 sm:grid-cols-2 xl:grid-cols-4 gap-3.5">
        <div className="rounded-[10px] border border-border bg-card p-4">
          <div className="text-xs text-muted-foreground">本月额度消耗 ({data.month})</div>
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
            {hasOpenAiPool
              ? `Gemini ${formatUsd(data.month_spent_usd)} · OpenAI ${formatUsd(data.openai_month_spent_usd ?? 0)}`
              : `已用 ${budgetPct.toFixed(1)}% · ${data.pricing_year} 费率生效`}
          </div>
        </div>

        <div className="rounded-[10px] border border-border bg-card p-4">
          <div className="text-xs text-muted-foreground">24h 调用量</div>
          <div className="mt-1.5 flex items-baseline gap-2 tabular">
            <DigitSwap
              value={data.calls_24h}
              className="text-2xl font-semibold tracking-tight text-foreground"
            />
            <span className="text-xs text-muted-foreground">次</span>
          </div>
          <div className="mt-4 flex items-center gap-3 text-xs text-muted-foreground mono tabular">
            <span>TTS {data.tts_24h}</span>
            <span>·</span>
            <span>STT {data.stt_24h}</span>
          </div>
        </div>

        <div className="rounded-[10px] border border-border bg-card p-4">
          <div className="text-xs text-muted-foreground">24h P95 延迟</div>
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
          <div className="text-xs text-muted-foreground">24h 回退 & 限流</div>
          <div className="mt-1.5 flex items-baseline gap-2 tabular">
            <DigitSwap
              value={`${(data.fallback_rate * 100).toFixed(1)}%`}
              className="text-2xl font-semibold tracking-tight text-foreground"
            />
            <span className="text-xs text-muted-foreground">回退率</span>
          </div>
          <div className="mt-4 flex items-center gap-3 text-xs text-muted-foreground mono tabular">
            <span>429: {data.rate_limits_24h}</span>
            <span>·</span>
            <span>失败: {data.errors_24h}</span>
          </div>
        </div>
      </section>

      {/* Main Chart + Channel Health */}
      <section className="grid grid-cols-1 lg:grid-cols-3 gap-4">
        <div className="lg:col-span-2 rounded-[10px] border border-border bg-card p-4 flex flex-col justify-between">
          <div className="flex flex-wrap items-center justify-between gap-2 mb-3">
            <div>
              <h2 className="text-sm font-semibold text-foreground">14 天趋势</h2>
              <p className="text-xs text-muted-foreground">按 UTC 自然日统计每日消费与路由分布</p>
            </div>
            <Tabs
              value={chartMetric}
              onValueChange={(v) => setChartMetric(v as "cost" | "requests")}
              variant="segment"
              sound={false}
            >
              <TabsList className="h-8">
                <TabsTrigger value="cost" className="text-xs px-2.5 py-1">
                  费用 USD
                </TabsTrigger>
                <TabsTrigger value="requests" className="text-xs px-2.5 py-1">
                  请求数
                </TabsTrigger>
              </TabsList>
            </Tabs>
          </div>

          <BarChart
            series={barSeries}
            categories={categories}
            layout={chartMetric === "requests" ? "stacked" : "grouped"}
            label="14 天趋势图"
            formatValue={(v) => (chartMetric === "cost" ? `$${v.toFixed(4)}` : `${v} 次`)}
            formatTick={(v) => (chartMetric === "cost" ? `$${v.toFixed(2)}` : `${v}`)}
            labels={{
              total: "合计",
              noData: "暂无数据",
            }}
          />
        </div>

        {/* Channel Health Card */}
        <div className="rounded-[10px] border border-border bg-card p-4 flex flex-col justify-between gap-4">
          <div className="space-y-3">
            <div className="flex items-center justify-between gap-2">
              <h2 className="text-sm font-semibold text-foreground">通道与健康度</h2>
              <Button
                variant="outline"
                size="sm"
                sound={false}
                onClick={onOpenAddKey}
                className="h-7 px-2.5 rounded-[7px] text-xs"
              >
                <Plus className="h-3.5 w-3.5" />
                添加 Key
              </Button>
            </div>

            <StatusBar
              data={statusData}
              statuses={HEALTH_STATUSES}
              label="近 14 日服务状态"
              className="space-y-2"
            />

            <div className="pt-2 space-y-2.5 border-t border-border">
              <div className="flex flex-wrap items-center justify-between gap-1.5 text-xs">
                <span className="text-muted-foreground">默认链路</span>
                <div className="flex flex-wrap items-center gap-1 mono text-[11px]">
                  {(data.routing_order?.length ? data.routing_order : ["gemini", "minimax", "openai"]).map(
                    (p, idx) => (
                      <span key={p} className="inline-flex items-center gap-1">
                        {idx > 0 ? <span className="text-muted-foreground">→</span> : null}
                        <span className="px-1.5 py-0.5 rounded bg-muted text-foreground">
                          {PROVIDER_META[p as keyof typeof PROVIDER_META]?.label ?? p}
                        </span>
                      </span>
                    ),
                  )}
                </div>
              </div>

              {data.keys.length === 0 ? (
                <p className="text-xs text-muted-foreground py-1">
                  尚未配置 Gemini Key。
                </p>
              ) : (
                data.keys.map((k) => {
                  const pct =
                    k.monthly_limit_usd > 0
                      ? Math.min(100, (k.spent_usd / k.monthly_limit_usd) * 100)
                      : 0;
                  return (
                    <div key={`gem-${k.id}`} className="space-y-1">
                      <div className="flex items-center justify-between text-xs">
                        <div className="flex items-center gap-1.5 min-w-0">
                          <span className="mono text-[10px] px-1 py-0.5 rounded bg-muted text-muted-foreground">
                            GEM
                          </span>
                          <span className="font-medium text-foreground truncate">
                            {k.name}
                          </span>
                          <span className="mono text-[11px] text-muted-foreground">
                            {k.masked_key}
                          </span>
                        </div>
                        <span className="mono tabular text-[11px] text-muted-foreground">
                          {formatUsd(k.spent_usd)} / {formatUsd(k.monthly_limit_usd)}
                        </span>
                      </div>
                      <div className="h-1.5 w-full rounded-full bg-muted overflow-hidden">
                        <div
                          className={cn(
                            "h-full rounded-full",
                            !k.enabled
                              ? "bg-muted-foreground/40"
                              : k.exhausted
                                ? "bg-[var(--status-err-fg)]"
                                : "bg-foreground",
                          )}
                          style={{ width: `${pct}%` }}
                        />
                      </div>
                    </div>
                  );
                })
              )}

              {(data.openai_keys ?? []).map((k) => {
                const pct =
                  k.monthly_limit_usd > 0
                    ? Math.min(100, (k.spent_usd / k.monthly_limit_usd) * 100)
                    : 0;
                return (
                  <div key={`oai-${k.id}`} className="space-y-1">
                    <div className="flex items-center justify-between text-xs">
                      <div className="flex items-center gap-1.5 min-w-0">
                        <span className="mono text-[10px] px-1 py-0.5 rounded bg-muted text-muted-foreground">
                          OAI
                        </span>
                        <span className="font-medium text-foreground truncate">
                          {k.name}
                        </span>
                        <span className="mono text-[11px] text-muted-foreground">
                          {k.masked_key}
                        </span>
                      </div>
                      <span className="mono tabular text-[11px] text-muted-foreground">
                        {formatUsd(k.spent_usd)} / {formatUsd(k.monthly_limit_usd)}
                      </span>
                    </div>
                    <div className="h-1.5 w-full rounded-full bg-muted overflow-hidden">
                      <div
                        className={cn(
                          "h-full rounded-full",
                          !k.enabled
                            ? "bg-muted-foreground/40"
                            : k.exhausted
                              ? "bg-[var(--status-err-fg)]"
                              : "bg-[var(--status-ok-fg)]",
                        )}
                        style={{ width: `${pct}%` }}
                      />
                    </div>
                  </div>
                );
              })}

              <div className="pt-2 border-t border-border flex items-center justify-between text-xs">
                <span className="text-muted-foreground">MiniMax 通道</span>
                <AnimatedBadge
                  size="sm"
                  status={
                    !data.minimax_configured
                      ? "neutral"
                      : data.fallback_enabled
                        ? "success"
                        : "warning"
                  }
                >
                  {!data.minimax_configured
                    ? "未配置 Key"
                    : data.fallback_enabled
                      ? "自动接管就绪"
                      : "已暂停自动回退"}
                </AnimatedBadge>
              </div>
            </div>
          </div>

          <button
            type="button"
            onClick={() => onNavigate("providers")}
            className="inline-flex items-center justify-between w-full px-3 h-8 rounded-[8px] border border-border bg-background hover:bg-muted/60 text-xs text-foreground transition-colors cursor-pointer"
          >
            <span>管理优先级与额度上限</span>
            <ArrowRight className="h-3.5 w-3.5 text-muted-foreground" />
          </button>
        </div>
      </section>

      {/* Recent Requests */}
      <section className="rounded-[10px] border border-border bg-card overflow-hidden">
        <div className="flex items-center justify-between px-4 py-3 border-b border-border">
          <div>
            <h2 className="text-sm font-semibold text-foreground">最近调用</h2>
            <p className="text-xs text-muted-foreground">点击任意记录查看完整路由决策轨迹</p>
          </div>
          <Button
            variant="ghost"
            size="sm"
            sound={false}
            onClick={() => onNavigate("logs")}
            className="h-8 px-2.5 rounded-[8px] text-xs"
          >
            全部流水
            <ArrowRight className="h-3.5 w-3.5" />
          </Button>
        </div>

        {data.recent_logs.length === 0 ? (
          <div className="px-4 py-8 text-center text-xs text-muted-foreground">
            暂无调用记录。去「路由与试听」合成一条语音，即可实时看到请求记录。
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
                      回退
                    </AnimatedBadge>
                  ) : log.status_code >= 400 ? (
                    <AnimatedBadge size="sm" status="danger">
                      {log.status_code}
                    </AnimatedBadge>
                  ) : (
                    <AnimatedBadge size="sm" status="success">
                      200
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
