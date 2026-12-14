import * as Tooltip from "@radix-ui/react-tooltip";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TitleBar } from "../../shared/components/TitleBar";
import { NotificationViewport } from "../../shared/components/notifications";
import { QuickFeedback } from "./QuickFeedback";

const { auth, submit } = vi.hoisted(() => ({
  auth: { connected: true },
  submit: vi.fn<(id: string, message: string) => Promise<void>>(),
}));

vi.mock("../auth/api", () => ({ useAuthStatus: () => ({ data: auth }) }));
vi.mock("../../shared/lib/tauri", async (importOriginal) => ({
  ...await importOriginal<typeof import("../../shared/lib/tauri")>(),
  desktopApi: { submitFeedback: submit },
  isTauri: () => true,
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isMaximized: async () => false,
    onResized: async () => () => undefined,
  }),
}));

function renderTitleBar() {
  render(
    <Tooltip.Provider>
      <TitleBar actions={<><button type="button">本地谱面播放器</button><QuickFeedback /><button type="button">下载中心</button></>} />
      <NotificationViewport />
    </Tooltip.Provider>,
  );
  return userEvent.setup();
}

describe("title bar quick feedback", () => {
  beforeEach(() => {
    auth.connected = true;
    submit.mockReset();
  });

  it("opens in title bar order, focuses the text field, and returns focus on Escape", async () => {
    const user = renderTitleBar();
    const trigger = screen.getByRole("button", { name: "快速反馈" });
    expect(trigger.previousElementSibling).toHaveTextContent("本地谱面播放器");
    expect(trigger.nextElementSibling).toHaveTextContent("下载中心");
    await user.click(trigger);
    expect(screen.getByRole("dialog", { name: "快速反馈" })).toBeVisible();
    expect(screen.getByRole("textbox", { name: "反馈内容" })).toHaveFocus();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();
  });

  it("requires a logged-in account", async () => {
    auth.connected = false;
    const user = renderTitleBar();
    await user.click(screen.getByRole("button", { name: "快速反馈" }));
    await user.type(screen.getByRole("textbox"), "我有一个建议");
    expect(screen.getByText("请先登录 osu! 再发送反馈。")).toBeVisible();
    expect(screen.getByRole("button", { name: "发送反馈" })).toBeDisabled();
    expect(submit).not.toHaveBeenCalled();
  });

  it("counts Unicode characters and rejects blank and overlong drafts", async () => {
    const user = renderTitleBar();
    await user.click(screen.getByRole("button", { name: "快速反馈" }));
    const field = screen.getByRole("textbox");
    const send = screen.getByRole("button", { name: "发送反馈" });
    fireEvent.change(field, { target: { value: "　 " } });
    expect(send).toBeDisabled();
    fireEvent.change(field, { target: { value: "譜🎵".repeat(1_000) } });
    expect(screen.getByText("2,000 / 2,000 字符")).toBeVisible();
    expect(send).toBeEnabled();
    fireEvent.change(field, { target: { value: "譜🎵".repeat(1_000) + "中" } });
    expect(screen.getByText("2,001 / 2,000 字符")).toBeVisible();
    expect(send).toBeDisabled();
  });

  it("prevents repeat clicks, retains a failed draft, and reuses its ID until success", async () => {
    let failFirst: (reason: { code: string; message: string }) => void = () => undefined;
    submit.mockImplementationOnce(() => new Promise<void>((_resolve, reject) => { failFirst = reject; }));
    submit.mockResolvedValueOnce(undefined);
    const user = renderTitleBar();
    const trigger = screen.getByRole("button", { name: "快速反馈" });
    await user.click(trigger);
    await user.type(screen.getByRole("textbox"), " 测试反馈 ");
    await user.dblClick(screen.getByRole("button", { name: "发送反馈" }));
    expect(submit).toHaveBeenCalledTimes(1);
    expect(submit).toHaveBeenCalledWith(expect.stringMatching(/^[\da-f-]{36}$/i), "测试反馈");
    expect(screen.getByRole("button", { name: "发送中…" })).toBeDisabled();
    failFirst({ code: "NETWORK_ERROR", message: "private transport diagnostic" });
    expect(await screen.findByRole("alert")).toHaveTextContent("无法连接反馈服务");
    await user.keyboard("{Escape}");
    await user.click(trigger);
    expect(screen.getByRole("textbox")).toHaveValue(" 测试反馈 ");
    await user.click(screen.getByRole("button", { name: "发送反馈" }));
    expect(submit.mock.calls[1]).toEqual(submit.mock.calls[0]);
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(screen.getByText("反馈已发送")).toBeVisible();
    await user.click(trigger);
    expect(screen.getByRole("textbox")).toHaveValue("");
  });

  it("retries a conflicting ID with a new ID and the same draft", async () => {
    submit.mockRejectedValueOnce({ code: "FEEDBACK_ID_CONFLICT", message: "ID already used" });
    submit.mockResolvedValueOnce(undefined);
    const user = renderTitleBar();
    await user.click(screen.getByRole("button", { name: "快速反馈" }));
    await user.type(screen.getByRole("textbox"), "测试反馈");
    const send = screen.getByRole("button", { name: "发送反馈" });
    await user.click(send);
    expect(await screen.findByRole("alert")).toHaveTextContent("反馈编号已更新");
    await user.click(send);
    expect(submit).toHaveBeenCalledTimes(2);
    expect(submit.mock.calls[1][0]).not.toBe(submit.mock.calls[0][0]);
    expect(submit.mock.calls[1][1]).toBe(submit.mock.calls[0][1]);
  });
});
