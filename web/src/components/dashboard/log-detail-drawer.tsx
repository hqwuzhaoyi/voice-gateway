"use client";

import { AlertTriangle, CheckCircle2, X } from "lucide-react";
import { AnimatedBadge, type AnimatedBadgeStatus } from "@/components/motion/animated-badge";
import { Button } from "@/components/motion/button/base";
import { Drawer } from "@/components/motion/drawer";
import type { RequestLogItem } from "@/lib/api";
import { useAppI18n } from "@/lib/app-i18n";
import { formatTs, formatUsd } from "./types";

interface LogDetailDrawerProps {
  log: RequestLogItem | null;
  onClose: () => void;
}

export function LogDetailDrawer({ log, onClose }: LogDetailDrawerProps) {
  const { tr } = useAppI18n();
  const statusInfo = (() => {
    if (!log) return { label: "-", badge: "neutral" as AnimatedBadgeStatus };
    if (log.status_code === 101) {
      return { label: "101 WS", badge: "success" as AnimatedBadgeStatus };
    }
    if (log.status_code >= 400) {
      return {
        label: tr(`失败 ${log.status_code}`, `Error ${log.status_code}`),
        badge: "danger" as AnimatedBadgeStatus,
      };
    }
    if (log.fallback_used) {
      return { label: tr("已回退", "Fallback"), badge: "warning" as AnimatedBadgeStatus };
    }
    if (log.rate_limited) {
      return {
        label: tr("触发 429 后成功", "Recovered 429"),
        badge: "warning" as AnimatedBadgeStatus,
      };
    }
    return { label: tr("成功", "Success"), badge: "success" as AnimatedBadgeStatus };
  })();

  return (
    <Drawer
      open={log !== null}
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      side="right"
      ariaLabel={tr("请求详情", "Request Details")}
      className="w-[460px] max-w-[92vw] p-0"
    >
      {log ? (
        <div className="flex h-full flex-col">
          <div className="flex items-center justify-between px-5 py-4 border-b border-border">
            <div>
              <div className="flex items-center gap-2">
                <span className="mono text-sm font-semibold text-foreground">
                  #{log.id} · {log.kind.toUpperCase()}
                </span>
                <AnimatedBadge size="sm" status={statusInfo.badge}>
                  {statusInfo.label}
                </AnimatedBadge>
              </div>
              <p className="text-xs text-muted-foreground mono mt-0.5">
                {formatTs(log.ts)}
              </p>
            </div>
            <Button
              variant="ghost"
              size="icon"
              sound={false}
              aria-label={tr("关闭详情", "Close details")}
              onClick={onClose}
              className="h-8 w-8 rounded-[8px]"
            >
              <X className="h-4 w-4" />
            </Button>
          </div>

          <div className="flex-1 overflow-y-auto px-5 py-4 space-y-5">
            <div className="grid grid-cols-2 gap-3 rounded-[10px] border border-border bg-card p-3.5 text-xs">
              <div>
                <div className="text-muted-foreground">{tr("命中通道", "Channel")}</div>
                <div className="font-medium mono mt-0.5 text-foreground">
                  {log.provider}
                </div>
              </div>
              <div>
                <div className="text-muted-foreground">{tr("耗时", "Latency")}</div>
                <div className="font-medium mono tabular mt-0.5 text-foreground">
                  {log.latency_ms} ms
                </div>
              </div>
              <div>
                <div className="text-muted-foreground">
                  {tr("请求模型 → 实际模型", "Requested → Resolved")}
                </div>
                <div className="font-medium mono mt-0.5 text-foreground truncate">
                  {log.requested_model || "default"} → {log.resolved_model || "-"}
                </div>
              </div>
              <div>
                <div className="text-muted-foreground">{tr("费用", "Cost")}</div>
                <div className="font-medium mono tabular mt-0.5 text-foreground">
                  {formatUsd(log.cost_usd, 6)}
                </div>
              </div>
              <div>
                <div className="text-muted-foreground">{tr("音色 / 格式", "Voice / Format")}</div>
                <div className="font-medium mono mt-0.5 text-foreground">
                  {log.voice || "-"} / {log.format || "-"}
                </div>
              </div>
              <div>
                <div className="text-muted-foreground">Tokens (In / Out)</div>
                <div className="font-medium mono tabular mt-0.5 text-foreground">
                  {log.input_tokens} / {log.output_tokens}
                </div>
              </div>
            </div>

            {log.error_msg ? (
              <div className="rounded-[10px] border border-[var(--status-err-bd)] bg-[var(--status-err-bg)] px-3.5 py-2.5 text-xs text-[var(--status-err-fg)]">
                <div className="font-medium flex items-center gap-1.5 mb-1">
                  <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                  {tr("错误信息", "Error")}
                </div>
                <p className="mono break-words">{log.error_msg}</p>
              </div>
            ) : null}

            <div>
              <h3 className="text-xs font-medium text-muted-foreground mb-2.5">
                {tr("路由决策轨迹", "Routing Trace")}
              </h3>
              {Array.isArray(log.trace) && log.trace.length > 0 ? (
                <ol className="space-y-2">
                  {log.trace.map((step, idx) => {
                    const isOk = step.status === "ok";
                    const isWarn =
                      step.status === "rate_limited" ||
                      step.status === "skipped" ||
                      step.status === "too_large";
                    return (
                      <li
                        key={`${step.step}-${idx}`}
                        className="rounded-[8px] border border-border bg-card px-3 py-2 text-xs"
                      >
                        <div className="flex items-center justify-between gap-2">
                          <div className="flex items-center gap-1.5 font-medium text-foreground">
                            {isOk ? (
                              <CheckCircle2 className="h-3.5 w-3.5 text-[var(--status-ok-fg)] shrink-0" />
                            ) : (
                              <AlertTriangle
                                className={
                                  isWarn
                                    ? "h-3.5 w-3.5 text-[var(--status-warn-fg)] shrink-0"
                                    : "h-3.5 w-3.5 text-[var(--status-err-fg)] shrink-0"
                                }
                              />
                            )}
                            <span className="mono">
                              {step.provider}
                              {step.key ? `:${step.key}` : ""}
                            </span>
                            <span className="text-muted-foreground">· {step.status}</span>
                          </div>
                          <span className="mono tabular text-muted-foreground">
                            {step.ms} ms
                          </span>
                        </div>
                        {step.detail ? (
                          <p className="mono text-[11px] text-muted-foreground mt-1 break-words">
                            {step.detail}
                          </p>
                        ) : null}
                      </li>
                    );
                  })}
                </ol>
              ) : (
                <p className="text-xs text-muted-foreground">
                  {tr("暂无详细路由轨迹记录。", "No routing trace recorded.")}
                </p>
              )}
            </div>
          </div>
        </div>
      ) : null}
    </Drawer>
  );
}
