import { createContext } from "react";

type RouteOverlayState = {
  open: boolean;
  close: () => void;
  finishExit: () => void;
};

export const RouteOverlayContext = createContext<RouteOverlayState | null>(null);

export function isOverlayRoute(pathname: string) {
  return pathname === "/settings" || pathname === "/tools" || /^\/tools\/(game|beatmaps|system|live)$/.test(pathname);
}
