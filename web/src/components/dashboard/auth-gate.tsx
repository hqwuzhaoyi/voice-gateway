"use client";

import { Lock, ShieldCheck } from "lucide-react";
import { useState, type FormEvent } from "react";
import { Alert, AlertDescription, AlertTitle } from "@/components/motion/alert";
import { StatefulButton, type ButtonState } from "@/components/motion/button/stateful";
import { Input } from "@/components/motion/input";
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
        setErrorMsg("失败次数过多，请等待 60 秒后重试。");
      } else if (err instanceof ApiError && err.status === 401) {
        setErrorMsg("访问口令不正确，请核对后重试。");
      } else {
        setErrorMsg(err instanceof Error ? err.message : "登录失败");
      }
      setTimeout(() => setBtnState("idle"), 1600);
    }
  };

  return (
    <div className="min-h-screen flex items-center justify-center bg-sidebar px-4 py-10">
      <div className="w-full max-w-[380px] rounded-[12px] border border-border bg-card p-6 shadow-sm">
        <div className="flex items-center gap-2.5 mb-5">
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
              仅限 LAN / Tailscale 内网管理
            </p>
          </div>
        </div>

        {!authConfigured ? (
          <Alert variant="warning" className="mb-4 rounded-[8px] border border-border">
            <AlertTitle className="text-xs font-medium">未配置访问口令</AlertTitle>
            <AlertDescription className="text-xs">
              请先在容器环境变量中设置 <code className="mono">ADMIN_PASSWORD</code> 或{" "}
              <code className="mono">GATEWAY_API_KEY</code>，再解锁控制台。
            </AlertDescription>
          </Alert>
        ) : null}

        <form onSubmit={handleSubmit} className="space-y-4">
          <Input
            label="管理口令"
            type="password"
            placeholder="输入访问口令"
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
            loadingText="验证中…"
            successText="已解锁"
            errorText="口令有误"
            sound={false}
            className="w-full h-9 rounded-[8px] text-sm font-medium"
          >
            解锁管理台
          </StatefulButton>
        </form>

        <div className="mt-5 pt-3 border-t border-border flex items-center justify-between text-[11px] text-muted-foreground">
          <span>Cookie 会话 · HttpOnly</span>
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
