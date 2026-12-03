import { useLayoutEffect, useRef, type ReactNode } from "react";

/** Animate new content without keying its tree or delaying navigation. */
export function MotionSurface({ changeKey, className, kind = "page", children }: {
  changeKey: string | null;
  className?: string;
  kind?: "page" | "section";
  children: ReactNode;
}) {
  const surface = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const node = surface.current;
    if (!node?.animate || changeKey === null) return;
    const preference = window.matchMedia?.("(prefers-reduced-motion: reduce)");
    const root = document.documentElement;
    if (preference?.matches || root.classList.contains("reduce-motion")) return;
    const tokens = getComputedStyle(node);
    const duration = Number.parseFloat(tokens.getPropertyValue(kind === "page" ? "--opp-motion-page-ms" : "--opp-motion-section-ms"));
    const animation = node.animate(
      [{ opacity: kind === "page" ? 0.78 : 0.86 }, { opacity: 1 }],
      { duration: Number.isFinite(duration) ? duration : 160, easing: tokens.getPropertyValue("--opp-motion-enter-ease").trim() || "ease-out" },
    );
    const cancelForPreference = () => { if (preference?.matches) animation.cancel(); };
    preference?.addEventListener?.("change", cancelForPreference);
    return () => {
      preference?.removeEventListener?.("change", cancelForPreference);
      animation.cancel();
    };
  }, [changeKey, kind]);

  return <div className={className} ref={surface}>{children}</div>;
}
