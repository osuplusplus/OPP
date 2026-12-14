import { lazy } from "react";
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Link, MemoryRouter, Outlet, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setAppReducedMotion } from "../shared/lib/motionPreference";
import { RouteContent } from "./RouteContent";

it("keeps navigation usable while a feature bundle is still loading", async () => {
  const PendingPage = lazy(() => new Promise<{ default: () => React.ReactNode }>(() => {}));
  render(<MemoryRouter initialEntries={["/slow"]}><Routes>
    <Route element={<><nav><Link to="/ready">切换页面</Link></nav><RouteContent /></>}>
      <Route path="slow" element={<PendingPage />} />
      <Route path="ready" element={<p>页面已切换</p>} />
    </Route>
  </Routes></MemoryRouter>);
  expect(screen.getByRole("status")).toHaveTextContent("正在加载页面");
  await userEvent.setup().click(screen.getByRole("link", { name: "切换页面" }));
  expect(await screen.findByText("页面已切换")).toBeInTheDocument();
  expect(screen.getByRole("navigation")).toBeVisible();
});

const animate = vi.fn(() => ({ cancel: vi.fn() }));
const originalAnimation = Object.getOwnPropertyDescriptor(Element.prototype, "animate");

beforeEach(() => {
  animate.mockClear();
  Object.defineProperty(Element.prototype, "animate", { configurable: true, value: animate });
});

afterEach(() => {
  if (originalAnimation) Object.defineProperty(Element.prototype, "animate", originalAnimation);
  else Reflect.deleteProperty(Element.prototype, "animate");
  document.documentElement.classList.remove("reduce-motion");
  vi.unstubAllGlobals();
});

function renderRoutedInputs() {
  return render(<MemoryRouter initialEntries={["/data/one"]}><Routes>
    <Route element={<><nav><Link to="/data/one?filter=x">筛选</Link><Link to="/data/two">下一页</Link></nav><RouteContent /></>}>
      <Route path="/data" element={<><input aria-label="保留草稿" /><Outlet /></>}>
        <Route path="one" element={<p>第一页</p>} />
        <Route path="two" element={<p>第二页</p>} />
      </Route>
    </Route>
  </Routes></MemoryRouter>);
}

it("animates pathname changes, without reanimating filters or remounting a shared page", async () => {
  const user = userEvent.setup();
  renderRoutedInputs();
  const draft = screen.getByRole("textbox", { name: "保留草稿" });
  await user.type(draft, "draft");
  expect(animate).toHaveBeenCalledTimes(1);
  await user.click(screen.getByRole("link", { name: "筛选" }));
  expect(animate).toHaveBeenCalledTimes(1);
  await user.click(screen.getByRole("link", { name: "下一页" }));
  expect(screen.getByText("第二页")).toBeInTheDocument();
  expect(animate).toHaveBeenCalledTimes(2);
  expect(screen.getByRole("textbox", { name: "保留草稿" })).toBe(draft);
  expect(draft).toHaveValue("draft");
});

it("respects either the application's or the OS's reduced-motion setting", async () => {
  const user = userEvent.setup();
  document.documentElement.classList.add("reduce-motion");
  renderRoutedInputs();
  expect(animate).not.toHaveBeenCalled();
  document.documentElement.classList.remove("reduce-motion");
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: true })));
  await user.click(screen.getByRole("link", { name: "下一页" }));
  expect(screen.getByText("第二页")).toBeInTheDocument();
  expect(animate).not.toHaveBeenCalled();
});

it("cancels an in-flight route transition when OPP enables reduced motion", () => {
  const cancel = vi.fn();
  animate.mockReturnValueOnce({ cancel });
  renderRoutedInputs();
  act(() => setAppReducedMotion(true));
  expect(cancel).toHaveBeenCalledOnce();
});
