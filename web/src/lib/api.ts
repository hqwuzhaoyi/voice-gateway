import type { ProtocolKind } from "@/components/dashboard/types";

export interface ChannelItem {
  id: number;
  name: string;
  protocol: ProtocolKind;
  masked_key: string;
  api_base: string;
  tts_model: string;
  stt_model: string;
  default_voice: string;
  capabilities: string;
  monthly_limit_usd: number;
  priority: number;
  enabled: boolean;
  spent_usd: number;
  remaining_usd: number;
  requests: number;
  input_tokens: number;
  output_tokens: number;
  exhausted: boolean;
  extra_json: string;
  created_at: number;
  updated_at: number;
}

export interface ModelAliasItem {
  alias: string;
  target_protocol: ProtocolKind;
  target_model: string;
  target_voice: string;
  enabled: boolean;
  updated_at: number;
}

export interface RouteGroupMember {
  protocol: ProtocolKind;
  tts_model: string;
  stt_model: string;
  voice: string;
  instructions: string;
  enabled: boolean;
}

export interface RouteGroupItem {
  slug: string;
  name: string;
  description: string;
  strategy: "priority" | "quota_first";
  fallback_enabled: boolean;
  members: RouteGroupMember[];
  is_default: boolean;
  enabled: boolean;
  updated_at: number;
}

export interface ProviderModelSpec {
  id: string;
  kind: "tts" | "stt" | "realtime";
  capabilities: string[];
  is_default: boolean;
  note: string;
}

export interface ProviderVoiceSpec {
  id: string;
  label: string;
  gender: string;
  note: string;
  is_default: boolean;
}

export interface ProviderSummaryItem {
  protocol: ProtocolKind;
  label: string;
  short: string;
  api_base: string;
  tts_model: string;
  stt_model: string;
  default_voice: string;
  month: string;
  spent_usd: number;
  limit_usd: number;
  remaining_usd: number;
  requests: number;
  active_channels: number;
  total_channels: number;
  models: ProviderModelSpec[];
  voices: ProviderVoiceSpec[];
}

export interface ProvidersSummaryResponse {
  month: string;
  pricing_year: number;
  providers: ProviderSummaryItem[];
}

export interface GeminiKeyItem {
  id: number;
  name: string;
  masked_key: string;
  monthly_limit_usd: number;
  priority: number;
  enabled: boolean;
  spent_usd: number;
  remaining_usd: number;
  requests: number;
  input_tokens: number;
  output_tokens: number;
  exhausted: boolean;
  created_at: number;
  updated_at: number;
}

export interface OpenAiKeyItem extends GeminiKeyItem {
  api_base: string;
}

export interface TraceStep {
  step: string;
  provider: string;
  key: string | null;
  status: string;
  detail: string;
  ms: number;
}

export interface RequestLogItem {
  id: number;
  ts: number;
  kind: "tts" | "stt" | "realtime" | string;
  status_code: number;
  provider: string;
  key_name: string | null;
  requested_model: string | null;
  resolved_model: string | null;
  voice: string | null;
  format: string | null;
  latency_ms: number;
  input_tokens: number;
  output_tokens: number;
  cost_usd: number;
  fallback_used: boolean;
  rate_limited: boolean;
  error_msg: string | null;
  trace: TraceStep[];
}

export interface DailyPoint {
  day: string;
  spent_usd: number;
  gemini_spent_usd: number;
  openai_spent_usd: number;
  xiaomi_mimo_spent_usd: number;
  requests: number;
  gemini_requests: number;
  openai_requests: number;
  minimax_requests: number;
  xiaomi_mimo_requests: number;
  fallbacks: number;
  rate_limits: number;
  errors: number;
}

export interface OverviewData {
  version: string;
  uptime_secs: number;
  month: string;
  pricing_year: number;
  month_spent_usd: number;
  month_limit_usd: number;
  active_keys: number;
  total_keys: number;
  openai_month_spent_usd: number;
  openai_month_limit_usd: number;
  openai_active_keys: number;
  openai_total_keys: number;
  xiaomi_mimo_month_spent_usd: number;
  xiaomi_mimo_month_limit_usd: number;
  xiaomi_mimo_active_keys: number;
  xiaomi_mimo_total_keys: number;
  total_active_channels: number;
  total_channels: number;
  calls_24h: number;
  tts_24h: number;
  stt_24h: number;
  realtime_24h?: number;
  p95_latency_ms: number;
  fallback_24h: number;
  fallback_rate: number;
  rate_limits_24h: number;
  errors_24h: number;
  fallback_enabled: boolean;
  routing_order: string[];
  minimax_configured: boolean;
  gemini_tts_model: string;
  gemini_stt_model: string;
  gemini_default_voice: string;
  openai_tts_model: string;
  openai_stt_model: string;
  openai_default_voice: string;
  xiaomi_mimo_tts_model: string;
  xiaomi_mimo_stt_model: string;
  xiaomi_mimo_default_voice: string;
  channels: ChannelItem[];
  keys: GeminiKeyItem[];
  openai_keys: OpenAiKeyItem[];
  daily_series: DailyPoint[];
  recent_logs: RequestLogItem[];
}

export interface AdminSettings {
  gemini_api_base: string;
  gemini_tts_model: string;
  gemini_stt_model: string;
  gemini_default_voice: string;
  openai_api_base: string;
  openai_tts_model: string;
  openai_stt_model: string;
  openai_default_voice: string;
  xiaomi_mimo_api_base: string;
  xiaomi_mimo_tts_model: string;
  xiaomi_mimo_stt_model: string;
  xiaomi_mimo_default_voice: string;
  routing_order: string[];
  minimax_api_base: string;
  minimax_stt_model: string;
  minimax_tts_model: string;
  minimax_default_voice: string;
  minimax_configured: boolean;
  minimax_masked_key: string;
  gateway_public_url: string;
  fallback_enabled: boolean;
  max_request_logs: number;
}

export interface SettingsPatch {
  gemini_api_base?: string;
  gemini_tts_model?: string;
  gemini_stt_model?: string;
  gemini_default_voice?: string;
  openai_api_base?: string;
  openai_tts_model?: string;
  openai_stt_model?: string;
  openai_default_voice?: string;
  xiaomi_mimo_api_base?: string;
  xiaomi_mimo_tts_model?: string;
  xiaomi_mimo_stt_model?: string;
  xiaomi_mimo_default_voice?: string;
  routing_order?: string[];
  minimax_api_base?: string;
  minimax_stt_model?: string;
  minimax_tts_model?: string;
  minimax_default_voice?: string;
  minimax_api_key?: string;
  gateway_public_url?: string;
  fallback_enabled?: boolean;
  max_request_logs?: number;
}

export interface GatewayTokenItem {
  id: number;
  name: string;
  masked_token: string;
  note: string;
  enabled: boolean;
  created_at: number;
  updated_at: number;
  last_used_at: number;
  today_requests: number;
  today_tokens: number;
  today_spent_usd: number;
  month_requests: number;
  month_tokens: number;
  month_spent_usd: number;
  total_requests: number;
  total_tokens: number;
  total_spent_usd: number;
}

export interface GatewayModelItem {
  id: string;
  object: string;
  created: number;
  owned_by: string;
  protocol: string;
  capabilities: string[];
  alias_target: string;
  note: string;
}

export interface GatewayInfoData {
  version: string;
  uptime_secs: number;
  listen_port: number;
  gateway_public_url: string;
  env_key_configured: boolean;
  routing_order: string[];
  protocols: string[];
  active_channels: number;
  total_channels: number;
  models: GatewayModelItem[];
  tokens: GatewayTokenItem[];
}

export interface LogsResponse {
  total: number;
  limit: number;
  offset: number;
  items: RequestLogItem[];
}

export interface AuthState {
  authenticated: boolean;
  auth_configured: boolean;
  auth_source: string;
}

export interface TestTtsResult {
  blob: Blob;
  url: string;
  contentType: string;
  provider: string;
  model: string;
  latencyMs: number;
  costUsd: number;
  fallbackUsed: boolean;
}

export interface TestSttResult {
  text: string;
  provider: string;
  model: string;
  latency_ms: number;
  cost_usd: number;
  fallback_used: boolean;
}

export class ApiError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

let onUnauthorizedHandler: (() => void) | null = null;
export function setUnauthorizedHandler(fn: (() => void) | null) {
  onUnauthorizedHandler = fn;
}

async function parseError(res: Response): Promise<string> {
  try {
    const data = await res.json();
    if (data?.error?.message) return String(data.error.message);
  } catch {
    // fallback to status text
  }
  return `HTTP ${res.status}`;
}

async function requestJson<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, {
    credentials: "include",
    ...init,
    headers: {
      "Content-Type": "application/json",
      ...(init?.headers ?? {}),
    },
  });
  if (res.status === 401) {
    onUnauthorizedHandler?.();
    throw new ApiError(401, await parseError(res));
  }
  if (!res.ok) {
    throw new ApiError(res.status, await parseError(res));
  }
  return res.json() as Promise<T>;
}

export const api = {
  authMe: () => requestJson<AuthState>("/api/admin/auth/me"),
  login: (password: string) =>
    requestJson<{ ok: boolean }>("/api/admin/auth/login", {
      method: "POST",
      body: JSON.stringify({ password }),
    }),
  logout: () =>
    requestJson<{ ok: boolean }>("/api/admin/auth/logout", {
      method: "POST",
    }),

  overview: () => requestJson<OverviewData>("/api/admin/overview"),

  listKeys: () => requestJson<{ keys: GeminiKeyItem[] }>("/api/admin/keys"),
  createKey: (payload: {
    name: string;
    api_key: string;
    monthly_limit_usd: number;
    enabled: boolean;
  }) =>
    requestJson<{ key: GeminiKeyItem }>("/api/admin/keys", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  updateKey: (
    id: number,
    payload: {
      name?: string;
      api_key?: string;
      monthly_limit_usd?: number;
      enabled?: boolean;
    },
  ) =>
    requestJson<{ key: GeminiKeyItem }>(`/api/admin/keys/${id}`, {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
  deleteKey: (id: number) =>
    requestJson<{ ok: boolean }>(`/api/admin/keys/${id}`, {
      method: "DELETE",
    }),
  reorderKeys: (ids: number[]) =>
    requestJson<{ keys: GeminiKeyItem[] }>("/api/admin/keys/reorder", {
      method: "PUT",
      body: JSON.stringify({ ids }),
    }),
  resetKey: (id: number, clearSpend = false) =>
    requestJson<{ key: GeminiKeyItem }>(`/api/admin/keys/${id}/reset`, {
      method: "POST",
      body: JSON.stringify({ clear_spend: clearSpend }),
    }),
  testKey: (id: number) =>
    requestJson<{
      ok: boolean;
      key: string;
      model: string;
      latency_ms?: number;
      error?: string;
    }>(`/api/admin/keys/${id}/test`, { method: "POST" }),

  resetLedger: () =>
    requestJson<{ ok: boolean; month: string }>("/api/admin/ledger/reset", {
      method: "POST",
    }),

  listOpenAiKeys: () =>
    requestJson<{ keys: OpenAiKeyItem[] }>("/api/admin/openai-keys"),
  createOpenAiKey: (payload: {
    name: string;
    api_key: string;
    api_base?: string;
    monthly_limit_usd: number;
    enabled: boolean;
  }) =>
    requestJson<{ key: OpenAiKeyItem }>("/api/admin/openai-keys", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  updateOpenAiKey: (
    id: number,
    payload: {
      name?: string;
      api_key?: string;
      api_base?: string;
      monthly_limit_usd?: number;
      enabled?: boolean;
    },
  ) =>
    requestJson<{ key: OpenAiKeyItem }>(`/api/admin/openai-keys/${id}`, {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
  deleteOpenAiKey: (id: number) =>
    requestJson<{ ok: boolean }>(`/api/admin/openai-keys/${id}`, {
      method: "DELETE",
    }),
  reorderOpenAiKeys: (ids: number[]) =>
    requestJson<{ keys: OpenAiKeyItem[] }>("/api/admin/openai-keys/reorder", {
      method: "PUT",
      body: JSON.stringify({ ids }),
    }),
  resetOpenAiKey: (id: number, clearSpend = false) =>
    requestJson<{ key: OpenAiKeyItem }>(`/api/admin/openai-keys/${id}/reset`, {
      method: "POST",
      body: JSON.stringify({ clear_spend: clearSpend }),
    }),
  testOpenAiKey: (id: number) =>
    requestJson<{
      ok: boolean;
      key: string;
      base: string;
      latency_ms?: number;
      error?: string;
    }>(`/api/admin/openai-keys/${id}/test`, { method: "POST" }),

  listChannels: () => requestJson<{ channels: ChannelItem[] }>("/api/admin/channels"),
  createChannel: (payload: {
    name: string;
    protocol: ProtocolKind;
    api_key: string;
    api_base?: string;
    tts_model?: string;
    stt_model?: string;
    default_voice?: string;
    capabilities?: string;
    monthly_limit_usd: number;
    enabled: boolean;
    extra_json?: string;
  }) =>
    requestJson<{ channel: ChannelItem }>("/api/admin/channels", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  updateChannel: (
    id: number,
    payload: {
      name?: string;
      protocol?: ProtocolKind;
      api_key?: string;
      api_base?: string;
      tts_model?: string;
      stt_model?: string;
      default_voice?: string;
      capabilities?: string;
      monthly_limit_usd?: number;
      enabled?: boolean;
      extra_json?: string;
    },
  ) =>
    requestJson<{ channel: ChannelItem }>(`/api/admin/channels/${id}`, {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
  deleteChannel: (id: number) =>
    requestJson<{ ok: boolean }>(`/api/admin/channels/${id}`, {
      method: "DELETE",
    }),
  reorderChannels: (ids: number[]) =>
    requestJson<{ channels: ChannelItem[] }>("/api/admin/channels/reorder", {
      method: "PUT",
      body: JSON.stringify({ ids }),
    }),
  resetChannel: (id: number, clearSpend = false) =>
    requestJson<{ channel: ChannelItem }>(`/api/admin/channels/${id}/reset`, {
      method: "POST",
      body: JSON.stringify({ clear_spend: clearSpend }),
    }),
  testChannel: (id: number) =>
    requestJson<{
      ok: boolean;
      channel: string;
      protocol: string;
      target?: string;
      latency_ms?: number;
      error?: string;
    }>(`/api/admin/channels/${id}/test`, { method: "POST" }),

  listAliases: () => requestJson<{ aliases: ModelAliasItem[] }>("/api/admin/aliases"),
  upsertAlias: (payload: {
    alias: string;
    target_protocol: ProtocolKind;
    target_model: string;
    target_voice?: string;
    enabled: boolean;
  }) =>
    requestJson<{ alias: ModelAliasItem }>("/api/admin/aliases", {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
  deleteAlias: (alias: string) =>
    requestJson<{ ok: boolean }>(`/api/admin/aliases/${encodeURIComponent(alias)}`, {
      method: "DELETE",
    }),

  listRouteGroups: () =>
    requestJson<{ groups: RouteGroupItem[] }>("/api/admin/route-groups"),
  upsertRouteGroup: (payload: {
    slug: string;
    name: string;
    description?: string;
    strategy: "priority" | "quota_first";
    fallback_enabled: boolean;
    members: RouteGroupMember[];
    enabled: boolean;
  }) =>
    requestJson<{ group: RouteGroupItem }>("/api/admin/route-groups", {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
  deleteRouteGroup: (slug: string) =>
    requestJson<{ ok: boolean }>(
      `/api/admin/route-groups/${encodeURIComponent(slug)}`,
      { method: "DELETE" },
    ),

  providersSummary: () =>
    requestJson<ProvidersSummaryResponse>("/api/admin/providers/summary"),
  resetProviderLedger: (protocol: ProtocolKind) =>
    requestJson<{ ok: boolean; protocol: string; month: string }>(
      `/api/admin/providers/${encodeURIComponent(protocol)}/reset-ledger`,
      { method: "POST" },
    ),

  gatewayInfo: () => requestJson<GatewayInfoData>("/api/admin/gateway"),
  listTokens: () => requestJson<{ tokens: GatewayTokenItem[] }>("/api/admin/tokens"),
  createToken: (name: string, note = "") =>
    requestJson<{ token: GatewayTokenItem; secret: string }>("/api/admin/tokens", {
      method: "POST",
      body: JSON.stringify({ name, note }),
    }),
  updateToken: (
    id: number,
    payload: { name?: string; note?: string; enabled?: boolean },
  ) =>
    requestJson<{ token: GatewayTokenItem }>(`/api/admin/tokens/${id}`, {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
  rotateToken: (id: number) =>
    requestJson<{ token: GatewayTokenItem; secret: string }>(
      `/api/admin/tokens/${id}/rotate`,
      { method: "POST" },
    ),
  revealToken: (id: number) =>
    requestJson<{ secret: string }>(`/api/admin/tokens/${id}/reveal`, {
      method: "POST",
    }),
  deleteToken: (id: number) =>
    requestJson<{ ok: boolean }>(`/api/admin/tokens/${id}`, {
      method: "DELETE",
    }),

  getSettings: () => requestJson<AdminSettings>("/api/admin/settings"),
  updateSettings: (patch: SettingsPatch) =>
    requestJson<AdminSettings>("/api/admin/settings", {
      method: "PUT",
      body: JSON.stringify(patch),
    }),
  testMinimax: () =>
    requestJson<{
      ok: boolean;
      latency_ms?: number;
      model?: string;
      error?: string;
    }>("/api/admin/minimax/test", { method: "POST" }),

  async testTts(payload: {
    input: string;
    model?: string;
    voice?: string;
    response_format?: string;
    instructions?: string;
    force_provider?: ProtocolKind;
    force_channel_id?: number;
  }): Promise<TestTtsResult> {
    const res = await fetch("/api/admin/test/tts", {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    if (res.status === 401) {
      onUnauthorizedHandler?.();
      throw new ApiError(401, await parseError(res));
    }
    if (!res.ok) {
      throw new ApiError(res.status, await parseError(res));
    }
    const blob = await res.blob();
    const url = URL.createObjectURL(blob);
    return {
      blob,
      url,
      contentType: res.headers.get("content-type") ?? "audio/mpeg",
      provider: res.headers.get("x-voice-provider") ?? "unknown",
      model: res.headers.get("x-voice-model") ?? "unknown",
      latencyMs: Number(res.headers.get("x-voice-latency-ms") ?? 0),
      costUsd: Number(res.headers.get("x-voice-cost-usd") ?? 0),
      fallbackUsed: res.headers.get("x-voice-fallback") === "true",
    };
  },

  async testStt(
    file: Blob,
    filename: string,
    forceProvider?: ProtocolKind,
  ): Promise<TestSttResult> {
    const form = new FormData();
    form.append("file", file, filename);
    if (forceProvider) {
      form.append("force_provider", forceProvider);
    }
    const res = await fetch("/api/admin/test/stt", {
      method: "POST",
      credentials: "include",
      body: form,
    });
    if (res.status === 401) {
      onUnauthorizedHandler?.();
      throw new ApiError(401, await parseError(res));
    }
    if (!res.ok) {
      throw new ApiError(res.status, await parseError(res));
    }
    return res.json() as Promise<TestSttResult>;
  },

  logs: (params: {
    limit?: number;
    offset?: number;
    kind?: string;
    provider?: string;
    status?: string;
    q?: string;
  }) => {
    const qs = new URLSearchParams();
    if (params.limit) qs.set("limit", String(params.limit));
    if (params.offset !== undefined) qs.set("offset", String(params.offset));
    if (params.kind && params.kind !== "all") qs.set("kind", params.kind);
    if (params.provider && params.provider !== "all")
      qs.set("provider", params.provider);
    if (params.status && params.status !== "all")
      qs.set("status", params.status);
    if (params.q && params.q.trim()) qs.set("q", params.q.trim());
    return requestJson<LogsResponse>(`/api/admin/logs?${qs.toString()}`);
  },
};
