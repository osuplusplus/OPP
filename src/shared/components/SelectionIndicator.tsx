import { motion } from "motion/react";
import { cn } from "../lib/cn";
import { useOppReducedMotion } from "../lib/motionPreference";

export function SelectionIndicator({ group, edge = "bottom" }: { group: string; edge?: "bottom" | "left" }) {
  const reduced = useOppReducedMotion();
  return <motion.span
    key={reduced ? "reduced" : "animated"}
    aria-hidden="true"
    className={cn("opp-selection-indicator", `opp-selection-indicator-${edge}`)}
    layoutId={reduced ? undefined : group}
    transition={{ duration: 0.16, ease: [0.23, 1, 0.32, 1] }}
  />;
}
