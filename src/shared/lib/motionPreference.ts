import { useSyncExternalStore } from "react";

const preferenceQuery = "(prefers-reduced-motion: reduce)";
const listeners = new Set<() => void>();

export function setAppReducedMotion(value: boolean) {
  document.documentElement.classList.toggle("reduce-motion", value);
  listeners.forEach((listener) => listener());
}

export function prefersReducedMotion() {
  return document.documentElement.classList.contains("reduce-motion") || (window.matchMedia?.(preferenceQuery)?.matches ?? false);
}

export function subscribeMotionPreference(listener: () => void) {
  const media = window.matchMedia?.(preferenceQuery);
  listeners.add(listener);
  media?.addEventListener?.("change", listener);
  return () => {
    listeners.delete(listener);
    media?.removeEventListener?.("change", listener);
  };
}

export function useOppReducedMotion() {
  return useSyncExternalStore(subscribeMotionPreference, prefersReducedMotion, () => false);
}

function subscribeVisibility(listener: () => void) {
  document.addEventListener("visibilitychange", listener);
  return () => document.removeEventListener("visibilitychange", listener);
}

export function useDocumentVisible() {
  return useSyncExternalStore(subscribeVisibility, () => !document.hidden, () => true);
}
