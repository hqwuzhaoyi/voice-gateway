"use client";

import {
  createColumnHelper,
  flexRender,
  getCoreRowModel,
  useReactTable,
} from "@tanstack/react-table";
import { ChevronLeft, ChevronRight, Search } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { AnimatedBadge } from "@/components/motion/animated-badge";
import { Button } from "@/components/motion/button/base";
import { Input } from "@/components/motion/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/motion/select";
import { api, type RequestLogItem } from "@/lib/api";
import { useAppI18n } from "@/lib/app-i18n";
import { formatTs, formatUsd } from "../types";

interface LogsViewProps {
  refreshSignal: number;
  onSelectLog: (log: RequestLogItem) => void;
}

const columnHelper = createColumnHelper<RequestLogItem>();
const PAGE_SIZE = 25;

export function LogsView({ refreshSignal, onSelectLog }: LogsViewProps) {
  const { tr } = useAppI18n();
  const [kind, setKind] = useState("all");
  const [provider, setProvider] = useState("all");
  const [status, setStatus] = useState("all");
  const [query, setQuery] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [offset, setOffset] = useState(0);
  const [total, setTotal] = useState(0);
  const [items, setItems] = useState<RequestLogItem[]>([]);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    const t = setTimeout(() => {
      setDebouncedQuery(query);
      setOffset(0);
    }, 240);
    return () => clearTimeout(t);
  }, [query]);

  const fetchLogs = useCallback(async () => {
    setLoading(true);
    try {
      const res = await api.logs({
        limit: PAGE_SIZE,
        offset,
        kind,
        provider,
        status,
        q: debouncedQuery,
      });
      setTotal(res.total);
      setItems(res.items);
    } finally {
      setLoading(false);
    }
  }, [offset, kind, provider, status, debouncedQuery]);

  useEffect(() => {
    void fetchLogs();
  }, [fetchLogs, refreshSignal]);

  const columns = useMemo(
    () => [
      columnHelper.accessor("ts", {
        header: tr("时间", "Time"),
        cell: (ctx) => (
          <span className="mono text-xs text-muted-foreground whitespace-nowrap">
            {formatTs(ctx.getValue())}
          </span>
        ),
      }),
      columnHelper.accessor("kind", {
        header: tr("类型", "Type"),
        cell: (ctx) => (
          <span className="mono text-[11px] uppercase px-1.5 py-0.5 rounded bg-muted text-foreground">
            {ctx.getValue()}
          </span>
        ),
      }),
      columnHelper.display({
        id: "model_voice",
        header: tr("模型 / 音色", "Model / Voice"),
        cell: (ctx) => {
          const row = ctx.row.original;
          return (
            <div className="min-w-0 max-w-[230px]">
              <div className="mono text-xs text-foreground truncate">
                {row.resolved_model || row.requested_model || "-"}
              </div>
              <div className="mono text-[11px] text-muted-foreground truncate">
                {[row.voice, row.format].filter(Boolean).join(" · ") || "-"}
              </div>
            </div>
          );
        },
      }),
      columnHelper.accessor("provider", {
        header: tr("命中通道", "Channel"),
        cell: (ctx) => (
          <span className="mono text-xs font-medium text-foreground">
            {ctx.getValue()}
          </span>
        ),
      }),
      columnHelper.display({
        id: "status_badge",
        header: tr("状态", "Status"),
        cell: (ctx) => {
          const row = ctx.row.original;
          if (row.status_code >= 400) {
            return (
              <AnimatedBadge size="sm" status="danger">
                {tr(`失败 ${row.status_code}`, `Error ${row.status_code}`)}
              </AnimatedBadge>
            );
          }
          if (row.fallback_used) {
            return (
              <AnimatedBadge size="sm" status="warning">
                {tr("回退", "Fallback")}
              </AnimatedBadge>
            );
          }
          if (row.rate_limited) {
            return (
              <AnimatedBadge size="sm" status="warning">
                {tr("429 重试成功", "429 Recovered")}
              </AnimatedBadge>
            );
          }
          return (
            <AnimatedBadge size="sm" status="success">
              {row.status_code === 101 ? "101 WS" : String(row.status_code || 200)}
            </AnimatedBadge>
          );
        },
      }),
      columnHelper.accessor("latency_ms", {
        header: tr("耗时", "Latency"),
        cell: (ctx) => (
          <span className="mono tabular text-xs text-muted-foreground">
            {ctx.getValue()} ms
          </span>
        ),
      }),
      columnHelper.accessor("cost_usd", {
        header: tr("费用", "Cost"),
        cell: (ctx) => (
          <span className="mono tabular text-xs text-foreground">
            {formatUsd(ctx.getValue(), 6)}
          </span>
        ),
      }),
    ],
    [tr],
  );

  const table = useReactTable({
    data: items,
    columns,
    getCoreRowModel: getCoreRowModel(),
  });

  const page = Math.floor(offset / PAGE_SIZE) + 1;
  const totalPages = Math.max(1, Math.ceil(total / PAGE_SIZE));

  return (
    <div className="space-y-4">
      {/* Filter Bar */}
      <div className="rounded-[10px] border border-border bg-card p-3 flex flex-wrap items-center gap-2.5">
        <div className="w-32">
          <Select
            value={kind}
            onValueChange={(v) => {
              setKind(v);
              setOffset(0);
            }}
          >
            <SelectTrigger className="h-8 rounded-[8px] px-2.5 text-xs">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">{tr("全部类型", "All Types")}</SelectItem>
              <SelectItem value="tts">{tr("TTS 合成", "TTS")}</SelectItem>
              <SelectItem value="stt">{tr("STT 识别", "STT")}</SelectItem>
              <SelectItem value="realtime">Realtime WS</SelectItem>
            </SelectContent>
          </Select>
        </div>

        <div className="w-36">
          <Select
            value={provider}
            onValueChange={(v) => {
              setProvider(v);
              setOffset(0);
            }}
          >
            <SelectTrigger className="h-8 rounded-[8px] px-2.5 text-xs">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">{tr("全部通道", "All Channels")}</SelectItem>
              <SelectItem value="gemini">Gemini</SelectItem>
              <SelectItem value="openai">OpenAI</SelectItem>
              <SelectItem value="minimax">MiniMax</SelectItem>
              <SelectItem value="xiaomi_mimo">{tr("小米 MiMo", "Xiaomi MiMo")}</SelectItem>
            </SelectContent>
          </Select>
        </div>

        <div className="w-36">
          <Select
            value={status}
            onValueChange={(v) => {
              setStatus(v);
              setOffset(0);
            }}
          >
            <SelectTrigger className="h-8 rounded-[8px] px-2.5 text-xs">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">{tr("全部状态", "All Status")}</SelectItem>
              <SelectItem value="ok">{tr("成功 (101/2xx)", "Success (101/2xx)")}</SelectItem>
              <SelectItem value="fallback">{tr("发生回退", "Fallback")}</SelectItem>
              <SelectItem value="429">{tr("触发 429", "Rate Limited")}</SelectItem>
              <SelectItem value="error">{tr("请求失败", "Failed")}</SelectItem>
            </SelectContent>
          </Select>
        </div>

        <div className="flex-1 min-w-[200px]">
          <Input
            value={query}
            onChange={setQuery}
            placeholder={tr(
              "搜索模型、音色、Key 名称或错误信息…",
              "Search model, voice, key name or error…",
            )}
            leftIcon={<Search className="h-3.5 w-3.5" />}
            classNames={{
              field: "h-8 rounded-[8px] px-2.5 border-border bg-background",
              input: "text-xs",
            }}
          />
        </div>
      </div>

      {/* Table */}
      <div className="rounded-[10px] border border-border bg-card overflow-hidden">
        <div className="overflow-x-auto">
          <table className="w-full text-left border-collapse">
            <thead>
              {table.getHeaderGroups().map((hg) => (
                <tr
                  key={hg.id}
                  className="border-b border-border bg-muted/40 text-[11px] font-medium text-muted-foreground"
                >
                  {hg.headers.map((header) => (
                    <th key={header.id} className="px-3.5 py-2.5 whitespace-nowrap">
                      {header.isPlaceholder
                        ? null
                        : flexRender(
                            header.column.columnDef.header,
                            header.getContext(),
                          )}
                    </th>
                  ))}
                </tr>
              ))}
            </thead>
            <tbody className="divide-y divide-border">
              {items.length === 0 ? (
                <tr>
                  <td
                    colSpan={columns.length}
                    className="px-4 py-10 text-center text-xs text-muted-foreground"
                  >
                    {loading
                      ? tr("加载流水中…", "Loading logs…")
                      : tr(
                          "没有符合筛选条件的调用记录",
                          "No matching request logs found",
                        )}
                  </td>
                </tr>
              ) : (
                table.getRowModel().rows.map((row) => (
                  <tr
                    key={row.id}
                    onClick={() => onSelectLog(row.original)}
                    className="hover:bg-muted/50 cursor-pointer transition-colors"
                  >
                    {row.getVisibleCells().map((cell) => (
                      <td key={cell.id} className="px-3.5 py-2.5">
                        {flexRender(cell.column.columnDef.cell, cell.getContext())}
                      </td>
                    ))}
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </div>

        {/* Pagination */}
        <div className="px-4 py-2.5 border-t border-border flex items-center justify-between text-xs text-muted-foreground">
          <span className="tabular mono">
            {tr(
              `共 ${total} 条 · 第 ${page} / ${totalPages} 页`,
              `${total} total · Page ${page} / ${totalPages}`,
            )}
          </span>
          <div className="flex items-center gap-1.5">
            <Button
              variant="outline"
              size="sm"
              sound={false}
              disabled={offset === 0}
              onClick={() => setOffset((o) => Math.max(0, o - PAGE_SIZE))}
              className="h-7 px-2 rounded-[7px] text-xs"
            >
              <ChevronLeft className="h-3.5 w-3.5" />
              {tr("上一页", "Prev")}
            </Button>
            <Button
              variant="outline"
              size="sm"
              sound={false}
              disabled={offset + PAGE_SIZE >= total}
              onClick={() => setOffset((o) => o + PAGE_SIZE)}
              className="h-7 px-2 rounded-[7px] text-xs"
            >
              {tr("下一页", "Next")}
              <ChevronRight className="h-3.5 w-3.5" />
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}
