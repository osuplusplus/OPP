import type { ReactNode } from "react";
import { MotionConfig } from "motion/react";
import { useOppReducedMotion } from "../lib/motionPreference";

export function MotionPreferences({ children }: { children: ReactNode }) {
  const reduced = useOppReducedMotion();
  return <MotionConfig reducedMotion={reduced ? "always" : "never"}>{children}</MotionConfig>;
}
