import { Suspense } from "react";
import { Outlet, useLocation } from "react-router-dom";
import { MotionSurface } from "../shared/components/MotionSurface";

/** A lazy feature may suspend; navigation and global controls must stay mounted. */
export function RouteContent() {
  const { pathname } = useLocation();
  const boundaryKey = pathname === "/data" || pathname.startsWith("/data/") ? "/data" : pathname;
  return <Suspense key={boundaryKey} fallback={<div role="status" className="grid min-h-64 place-items-center text-sm text-slate-400">正在加载页面…</div>}>
    <MotionSurface changeKey={pathname}><Outlet /></MotionSurface>
  </Suspense>;
}
