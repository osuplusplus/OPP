import * as Dialog from "@radix-ui/react-dialog";
import { useContext, useRef, type ReactNode } from "react";
import { useNavigate } from "react-router-dom";
import { X } from "lucide-react";
import { RouteOverlayContext } from "../../app/routeOverlay";

export function RouteDialog({ title, closeLabel = `关闭${title}`, children }: { title: string; closeLabel?: string; children: ReactNode }) {
  const overlay = useContext(RouteOverlayContext);
  const navigate = useNavigate();
  const opener = useRef<HTMLElement | null>(null);
  return <Dialog.Root open={overlay?.open ?? true} onOpenChange={(open) => { if (!open) { if (overlay) overlay.close(); else navigate("/online/beatmaps", { replace: true }); } }}>
    <Dialog.Portal>
      <Dialog.Overlay data-opp-motion="scrim" className="fixed inset-0 z-[70] bg-black/50" />
      <Dialog.Content
        data-dialog-layout="route"
        data-opp-motion="workspace"
        aria-describedby={undefined}
        className="fixed left-1/2 top-1/2 z-[71] flex h-[90dvh] w-[calc(100vw-32px)] max-w-6xl -translate-x-1/2 -translate-y-1/2 overflow-hidden rounded-xl border border-[var(--line-subtle)] bg-[var(--surface)] shadow-2xl"
        onAnimationEnd={(event) => { if (event.target === event.currentTarget && overlay?.open === false) overlay.finishExit(); }}
        onOpenAutoFocus={() => { opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null; }}
        onCloseAutoFocus={(event) => {
          const previous = opener.current;
          if (previous?.isConnected && document.activeElement === document.body) {
            event.preventDefault();
            previous.focus({ preventScroll: true });
          }
        }}
      >
        <Dialog.Title className="sr-only">{title}</Dialog.Title>
        <Dialog.Close asChild>
          <button
            aria-label={closeLabel}
            className="absolute right-3 top-3 z-10 grid size-9 place-items-center rounded-lg border border-white/[0.08] bg-black/20 text-slate-400 transition-colors hover:bg-white/[0.08] hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--theme-primary)]"
            title={closeLabel}
            type="button"
          >
            <X className="size-5" />
          </button>
        </Dialog.Close>
        {children}
      </Dialog.Content>
    </Dialog.Portal>
  </Dialog.Root>;
}
