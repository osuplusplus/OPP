import * as Dialog from "@radix-ui/react-dialog";
import * as Tooltip from "@radix-ui/react-tooltip";
import { MessageSquare, X } from "lucide-react";
import { useId, useRef, useState, type FormEvent } from "react";
import { useAuthStatus } from "../auth/api";
import { notification } from "../../shared/components/notifications";
import { TitleBarPanel, titleBarPanelTriggerClass } from "../../shared/components/TitleBarPanel";
import { Button } from "../../shared/components/ui";
import { desktopApi, isTauri, normalizeError } from "../../shared/lib/tauri";

const MAX_LENGTH = 2_000;
const trimMessage = (value: string) => value.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");

function feedbackId() {
  if (typeof crypto.randomUUID === "function") return crypto.randomUUID();

  // Some WebKit origins expose getRandomValues without randomUUID.
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
  return [hex.slice(0, 8), hex.slice(8, 12), hex.slice(12, 16), hex.slice(16, 20), hex.slice(20)].join("-");
}

function submissionError({ code, retry_after_seconds: retryAfter }: ReturnType<typeof normalizeError>) {
  if (code === "FEEDBACK_HTTPS_REQUIRED" || code === "HTTPS_REQUIRED") return "反馈服务暂未开放，请稍后重试。";
  if (code === "RATE_LIMITED") {
    return retryAfter ? `提交过于频繁，请在 ${retryAfter} 秒后重试。` : "提交过于频繁，请稍后重试。";
  }
  if (["AUTH_REQUIRED", "HUB_AUTH_REQUIRED", "INVALID_TOKEN", "INVALID_SESSION"].includes(code)) {
    return "登录会话已失效，请重新连接 osu! 后重试。";
  }
  if (code === "DEVICE_REVOKED") return "此设备的 PackHub 会话已被撤销，请重新连接后重试。";
  if (code === "INVALID_FEEDBACK" || code === "INVALID_REQUEST") {
    return "反馈需包含 1 至 2,000 字符，请检查正文中的非文本字符。";
  }
  if (code === "PAYLOAD_TOO_LARGE") return "反馈内容过大，请缩短后重试。";
  if (code === "FEEDBACK_ID_CONFLICT") return "反馈编号已更新，请重新发送。";
  if (code === "NETWORK_ERROR") return "无法连接反馈服务，请检查网络后重试。";
  return "反馈发送失败，请稍后重试。";
}

export function QuickFeedback() {
  const auth = useAuthStatus();
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const pending = useRef(false);
  const submission = useRef<{ id: string; message: string } | null>(null);
  const field = useRef<HTMLTextAreaElement>(null);
  const fieldId = useId();
  const counterId = useId();
  const desktop = isTauri();
  const connected = auth.data?.connected === true;
  const message = trimMessage(draft);
  const length = Array.from(message).length;
  const canSend = desktop && connected && length > 0 && length <= MAX_LENGTH && !sending;

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!canSend || pending.current) return;
    pending.current = true;
    setSending(true);
    setError(null);
    try {
      if (submission.current?.message !== message) submission.current = { id: feedbackId(), message };
      await desktopApi.submitFeedback(submission.current.id, message);
      submission.current = null;
      setDraft("");
      setOpen(false);
      notification.success("反馈已发送");
    } catch (cause) {
      const failure = normalizeError(cause);
      if (failure.code === "FEEDBACK_ID_CONFLICT") submission.current = null;
      setError(submissionError(failure));
    } finally {
      pending.current = false;
      setSending(false);
    }
  }

  return (
    <Dialog.Root open={open} onOpenChange={setOpen}>
      <Tooltip.Root>
        <Tooltip.Trigger asChild>
          <Dialog.Trigger asChild>
            <button aria-label="快速反馈" className={titleBarPanelTriggerClass} type="button">
              <MessageSquare aria-hidden="true" size={17} />
            </button>
          </Dialog.Trigger>
        </Tooltip.Trigger>
        <Tooltip.Portal>
          <Tooltip.Content side="bottom" sideOffset={6} className="z-[260] rounded-md border border-[var(--line-subtle)] bg-[var(--surface-panel)] px-2 py-1 text-xs text-[var(--text)]">
            快速反馈
          </Tooltip.Content>
        </Tooltip.Portal>
      </Tooltip.Root>
      <TitleBarPanel
        open={open}
        className="border-[var(--line-subtle)] bg-[var(--surface-panel)] shadow-xl"
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          field.current?.focus();
        }}
      >
        <header className="flex items-center gap-3 border-b border-[var(--line-subtle)] px-4 py-3">
          <MessageSquare aria-hidden="true" className="text-[var(--theme-primary)]" size={19} />
          <Dialog.Title className="flex-1 text-base font-semibold">快速反馈</Dialog.Title>
          <Dialog.Close asChild>
            <Button aria-label="关闭快速反馈" size="icon" variant="ghost"><X size={17} /></Button>
          </Dialog.Close>
        </header>
        <form className="min-h-0 space-y-3 overflow-y-auto p-4" onSubmit={(event) => void submit(event)}>
          <Dialog.Description className="text-sm text-[var(--text-muted)]">
            告诉我们你遇到的问题或想分享的建议。请勿填写密码或令牌。
          </Dialog.Description>
          <label className="block text-sm font-medium" htmlFor={fieldId}>反馈内容</label>
          <textarea
            ref={field}
            id={fieldId}
            aria-describedby={counterId}
            aria-invalid={length > MAX_LENGTH}
            className="block w-full resize-y rounded-lg border border-[var(--line-subtle)] bg-[var(--surface-panel-strong)] p-3 text-sm outline-none focus-visible:ring-2 focus-visible:ring-[var(--theme-primary)]"
            rows={5}
            readOnly={sending}
            value={draft}
            onChange={(event) => {
              setDraft(event.target.value);
              setError(null);
            }}
          />
          {!desktop && <p className="text-sm text-[var(--text-muted)]">请在 OPP 桌面应用中发送反馈。</p>}
          {desktop && !connected && (
            <p className="text-sm text-[var(--text-muted)]">
              {auth.isPending ? "正在检查 osu! 登录状态…" : "请先登录 osu! 再发送反馈。"}
            </p>
          )}
          {error && <p role="alert" className="text-sm text-rose-500">{error}</p>}
          <div className="flex items-center justify-between gap-3">
            <p id={counterId} className={length > MAX_LENGTH ? "text-xs text-rose-500" : "text-xs text-[var(--text-muted)]"}>
              {length.toLocaleString("zh-CN")} / 2,000 字符
            </p>
            <Button disabled={!canSend} type="submit" variant="primary" size="sm">
              {sending ? "发送中…" : "发送反馈"}
            </Button>
          </div>
        </form>
      </TitleBarPanel>
    </Dialog.Root>
  );
}
