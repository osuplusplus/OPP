import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { OnboardingTour } from "./OnboardingTour";
import { needsOnboarding, onboardingSteps } from "./tourContent";

function stubAnimationFrames() {
  let queue: FrameRequestCallback[] = [];
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    queue.push(callback);
    return queue.length;
  });
  vi.stubGlobal("cancelAnimationFrame", (handle: number) => {
    queue = queue.filter((_, index) => index !== handle - 1);
  });
  return () => {
    const current = queue;
    queue = [];
    for (const callback of current) act(() => callback(16));
  };
}

describe("OnboardingTour", () => {
  beforeEach(() => {
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      value: vi.fn(),
    });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("moves through steps and completes the tour", async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(<OnboardingTour onClose={onClose} reduceMotion />);

    expect(screen.queryByText(/交流群|加入 QQ 群/)).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "欢迎使用 OPP" })).toBeInTheDocument();
    for (let index = 1; index < onboardingSteps.length; index += 1) {
      await user.click(screen.getByRole("button", { name: "下一步" }));
      expect(screen.getByRole("heading", { name: onboardingSteps[index].title })).toBeInTheDocument();
    }
    expect(screen.queryByText(/交流群|加入 QQ 群/)).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "完成" }));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("supports going back and closing with Escape", async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(<OnboardingTour onClose={onClose} reduceMotion={false} />);

    await user.click(screen.getByRole("button", { name: "下一步" }));
    await user.click(screen.getByRole("button", { name: "上一步" }));
    expect(screen.getByRole("heading", { name: "欢迎使用 OPP" })).toBeInTheDocument();

    fireEvent.keyDown(document, { key: "Escape" });
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("traps focus and restores the previous focus when removed", async () => {
    const launcher = document.createElement("button");
    document.body.appendChild(launcher);
    launcher.focus();
    const { unmount } = render(<OnboardingTour onClose={vi.fn()} reduceMotion />);

    await waitFor(() => expect(screen.getByRole("dialog")).toHaveFocus());
    unmount();
    expect(launcher).toHaveFocus();
    launcher.remove();
  });

  it("blocks middle-click autoscroll on the tour layer without affecting left clicks", () => {
    render(<OnboardingTour onClose={vi.fn()} reduceMotion />);
    const layer = screen.getByTestId("onboarding-tour");

    const middle = fireEvent.mouseDown(layer, { button: 1 });
    expect(middle).toBe(false);

    const left = fireEvent.mouseDown(layer, { button: 0 });
    expect(left).toBe(true);
  });

  it("temporarily expands a collapsed module for its guide step", async () => {
    const details = document.createElement("details");
    const summary = document.createElement("summary");
    summary.textContent = "数值范围";
    details.appendChild(summary);
    document.body.appendChild(details);

    const { unmount } = render(
      <OnboardingTour
        onClose={vi.fn()}
        reduceMotion
        steps={[{
          title: "数值范围",
          description: "限制搜索数值。",
          example: "设置 5–6 星。",
          targetText: "数值范围",
          expandTarget: true,
        }]}
      />,
    );

    await waitFor(() => expect(details.open).toBe(true));
    expect(screen.getByText("设置 5–6 星。")).toBeInTheDocument();
    unmount();
    expect(details.open).toBe(false);
    details.remove();
  });

  it("never targets its own panel title and stays centered across frames when no real target matches", () => {
    const runFrame = stubAnimationFrames();
    render(
      <OnboardingTour
        onClose={vi.fn()}
        reduceMotion
        steps={[{
          title: "新建收藏夹",
          description: "创建一个新的收藏夹。",
          example: "输入名称后点击创建。",
          targetText: "新建收藏夹",
        }]}
      />,
    );

    runFrame();
    const tour = screen.getByTestId("onboarding-tour");
    const dialog = screen.getByRole("dialog");
    expect(tour.querySelector(".pointer-events-none")).toBeNull();
    expect(dialog.style.opacity).toBe("1");
    const centeredLeft = dialog.style.left;
    const centeredTop = dialog.style.top;

    for (let frame = 0; frame < 5; frame += 1) runFrame();
    expect(tour.querySelector(".pointer-events-none")).toBeNull();
    expect(dialog.style.left).toBe(centeredLeft);
    expect(dialog.style.top).toBe(centeredTop);
  });

  it("locates a real target that appears later even when it shares the panel title text", () => {
    const runFrame = stubAnimationFrames();
    render(
      <OnboardingTour
        onClose={vi.fn()}
        reduceMotion
        steps={[{
          title: "新建收藏夹",
          description: "创建一个新的收藏夹。",
          example: "输入名称后点击创建。",
          targetText: "新建收藏夹",
        }]}
      />,
    );

    runFrame();
    const tour = screen.getByTestId("onboarding-tour");
    expect(tour.querySelector(".pointer-events-none")).toBeNull();

    const button = document.createElement("button");
    button.textContent = "新建收藏夹";
    button.getBoundingClientRect = () => ({
      x: 500,
      y: 300,
      left: 500,
      top: 300,
      width: 120,
      height: 36,
      right: 620,
      bottom: 336,
      toJSON: () => ({}),
    } as DOMRect);
    document.body.appendChild(button);

    runFrame();
    const highlight = tour.querySelector<HTMLElement>(".pointer-events-none");
    expect(highlight).not.toBeNull();
    expect(highlight!.style.left).toBe("494px");
    expect(highlight!.style.top).toBe("294px");
    expect(highlight!.style.width).toBe("132px");
    expect(highlight!.style.height).toBe("48px");
    expect(screen.getByRole("dialog").style.opacity).toBe("1");
    button.remove();
  });
});

describe("needsOnboarding", () => {
  it("treats missing and older versions as unseen", () => {
    expect(needsOnboarding(undefined)).toBe(true);
    expect(needsOnboarding(0)).toBe(true);
    expect(needsOnboarding(1)).toBe(false);
  });
});
