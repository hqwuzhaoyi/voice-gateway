"use client";

import { Languages, Lock, ShieldCheck } from "lucide-react";
import { useState, type FormEvent } from "react";
import { Alert, AlertDescription, AlertTitle } from "@/components/motion/alert";
import { StatefulButton, type ButtonState } from "@/components/motion/button/stateful";
import { Input } from "@/components/motion/input";
import { useAppI18n } from "@/lib/app-i18n";
import { ApiError, api } from "@/lib/api";

interface AuthGateProps {
  authConfigured: boolean;
  authSource: string;
  onAuthenticated: () => void;
}

export function AuthGate({
  authConfigured,
  authSource,
  onAuthenticated,
}: AuthGateProps) {
  const { lang, toggleLang, tr } = useAppI18n();
  const [password, setPassword] = useState("");
  const [btnState, setBtnState] = useState<ButtonState>("idle");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!password.trim() || btnState === "loading") return;
    setErrorMsg(null);
    setBtnState("loading");
    try {
      await api.login(password);
      setBtnState("success");
      setTimeout(() => onAuthenticated(), 260);
    } catch (err) {
      setBtnState("error");
      if (err instanceof ApiError && err.status === 429) {
        setErrorMsg(
          tr(
            "失败次数过多，请等待 60 秒后重试。",
            "Too many attempts. Please wait 60s and retry.",
          ),
        );
      } else if (err instanceof ApiError && err.status === 401) {
        setErrorMsg(
          tr(
            "访问口令不正确，请核对后重试。",
            "Incorrect passphrase. Please verify and try again.",
          ),
        );
      } else {
        setErrorMsg(
          err instanceof Error ? err.message : tr("登录失败", "Sign-in failed"),
        );
      }
      setTimeout(() => setBtnState("idle"), 1600);
    }
  };

  return (
    <div className="min-h-screen flex items-center justify-center bg-sidebar px-4 py-10">
      <div className="w-full max-w-[380px] rounded-[12px] border border-border bg-card p-6 shadow-sm">
        <div className="flex items-start justify-between gap-2 mb-5">
          <div className="flex items-center gap-2.5">
            <div className="h-8 w-8 rounded-[8px] border border-border bg-background grid place-items-center text-foreground shrink-0">
              <ShieldCheck className="h-4 w-4" />
            </div>
            <div>
              <div className="flex items-baseline gap-2">
                <span className="text-[15px] font-semibold tracking-tight text-foreground">
                  voice-gateway
                </span>
                <span className="mono text-[11px] text-muted-foreground">:8092</span>
              </div>
              <p className="text-xs text-muted-foreground">
                {tr("仅限 LAN / Tailscale 内网管理", "LAN / Tailscale Admin Console")}
              </p>
            </div>
          </div>

          <button
            type="button"
            onClick={toggleLang}
            className="inline-flex items-center gap-1 h-7 px-2 rounded-[6px] border border-border bg-background hover:bg-muted text-[11px] text-muted-foreground hover:text-foreground transition-colors cursor-pointer shrink-0"
            title={tr("切换界面语言", "Switch language")}
          >
            <Languages className="h-3 w-3" />
            <span className="mono">{lang === "zh" ? "中文" : "EN"}</span>
          </button>
        </div>

        {!authConfigured ? (
          <Alert variant="warning" className="mb-4 rounded-[8px] border border-border">
            <AlertTitle className="text-xs font-medium">
              {tr("未配置访问口令", "Admin passphrase not configured")}
            </AlertTitle>
            <AlertDescription className="text-xs">
              {tr("请先在容器环境变量中设置 ", "Set ")}
              <code className="mono">ADMIN_PASSWORD</code>
              {tr(" 或 ", " or ")}
              <code className="mono">GATEWAY_API_KEY</code>
              {tr("，再解锁控制台。", " in container env before unlocking.")}
            </AlertDescription>
          </Alert>
        ) : null}

        <form onSubmit={handleSubmit} className="space-y-4">
          <Input
            label={tr("管理口令", "Passphrase")}
            type="password"
            placeholder={tr("输入访问口令", "Enter admin passphrase")}
            value={password}
            onChange={(val) => {
              setPassword(val);
              if (errorMsg) setErrorMsg(null);
            }}
            leftIcon={<Lock className="h-3.5 w-3.5" />}
            error={errorMsg ?? undefined}
            autoFocus
            disabled={!authConfigured || btnState === "loading"}
            classNames={{
              label: "text-xs font-medium text-muted-foreground mb-1.5",
              field: "h-9 rounded-[8px] px-3 border-border bg-background",
              input: "text-sm",
            }}
          />

          <StatefulButton
            type="submit"
            state={btnState}
            disabled={!authConfigured || !password.trim()}
            loadingText={tr("验证中…", "Verifying…")}
            successText={tr("已解锁", "Unlocked")}
            errorText={tr("口令有误", "Invalid")}
            sound={false}
            className="w-full h-9 rounded-[8px] text-sm font-medium"
          >
            {tr("解锁管理台", "Unlock Console")}
          </StatefulButton>
        </form>

        <div className="mt-5 pt-3 border-t border-border flex items-center justify-between text-[11px] text-muted-foreground">
          <span>{tr("Cookie 会话 · HttpOnly", "Session Cookie · HttpOnly")}</span>
          <span className="mono">
            {authSource === "ADMIN_PASSWORD"
              ? "ADMIN_PASSWORD"
              : authSource === "GATEWAY_API_KEY"
                ? "GATEWAY_API_KEY"
                : "UNCONFIGURED"}
          </span>
        </div>
      </div>
    </div>
  );
}
