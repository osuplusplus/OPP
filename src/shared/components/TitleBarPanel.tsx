import * as Dialog from "@radix-ui/react-dialog";
import type { ComponentPropsWithoutRef, ReactNode } from "react";
import { RemoveScroll } from "react-remove-scroll";
import { cn } from "../lib/cn";

export const titleBarPanelTriggerClass = "flex h-full min-w-11 items-center justify-center gap-2 px-2 text-xs tabular-nums text-[var(--text-muted)] hover:bg-[var(--surface-interactive-hover)] hover:text-[var(--text)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[var(--theme-primary)]";

export function TitleBarPanel({ open, className, scrimClassName, children, onOpenAutoFocus }: {
  open: boolean;
  className?: string;
  scrimClassName?: string;
  children: ReactNode;
  onOpenAutoFocus?: ComponentPropsWithoutRef<typeof Dialog.Content>["onOpenAutoFocus"];
}) {
  return (
    <Dialog.Portal>
      <div aria-hidden="true" data-state={open ? "open" : "closed"} data-opp-motion="scrim" className={cn("pointer-events-auto fixed inset-0 z-[250]", scrimClassName ?? "bg-black/25")} />
      <RemoveScroll allowPinchZoom forwardProps removeScrollBar={false}>
        <Dialog.Content
          data-dialog-layout="popover"
          data-opp-motion="anchored"
          onOpenAutoFocus={onOpenAutoFocus}
          className={cn("fixed right-3 top-[calc(var(--titlebar-height)+8px)] z-[255] flex max-h-[calc(100dvh-var(--titlebar-height)-20px)] w-[min(485px,calc(100vw-24px))] flex-col overflow-hidden rounded-2xl border text-[var(--text)] outline-none", className)}
        >
          {children}
        </Dialog.Content>
      </RemoveScroll>
    </Dialog.Portal>
  );
}
