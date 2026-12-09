import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useAudioPreview } from "./useAudioPreview";

/** jsdom 不会真的播放音频，这里只记录调用，用来验证状态机。 */
class FakeAudio {
  static instances: FakeAudio[] = [];
  src: string;
  volume = 1;
  paused = true;
  onended: (() => void) | null = null;
  onerror: (() => void) | null = null;
  play = vi.fn(async () => {
    this.paused = false;
  });
  pause = vi.fn(() => {
    this.paused = true;
  });

  constructor(src: string) {
    this.src = src;
    FakeAudio.instances.push(this);
  }
}

beforeEach(() => {
  FakeAudio.instances = [];
  vi.stubGlobal("Audio", FakeAudio);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("useAudioPreview", () => {
  it("plays the preview at the configured volume", async () => {
    const { result } = renderHook(() => useAudioPreview(40));
    await act(async () => result.current.toggle(7, "https://b.ppy.sh/preview/7.mp3"));

    expect(FakeAudio.instances).toHaveLength(1);
    expect(FakeAudio.instances[0].volume).toBeCloseTo(0.4, 5);
    expect(FakeAudio.instances[0].play).toHaveBeenCalled();
    expect(result.current.playingId).toBe(7);
  });

  it("stops the previous track when another one starts", async () => {
    const { result } = renderHook(() => useAudioPreview(100));
    await act(async () => result.current.toggle(1, "https://b.ppy.sh/preview/1.mp3"));
    await act(async () => result.current.toggle(2, "https://b.ppy.sh/preview/2.mp3"));

    expect(FakeAudio.instances[0].pause).toHaveBeenCalled();
    expect(FakeAudio.instances[1].paused).toBe(false);
    expect(result.current.playingId).toBe(2);
  });

  it("toggles off when the same track is requested again", async () => {
    const { result } = renderHook(() => useAudioPreview(100));
    await act(async () => result.current.toggle(1, "https://b.ppy.sh/preview/1.mp3"));
    await act(async () => result.current.toggle(1, "https://b.ppy.sh/preview/1.mp3"));

    expect(result.current.playingId).toBeNull();
    expect(FakeAudio.instances[0].paused).toBe(true);
  });

  it("completes protocol-relative preview urls before playing", async () => {
    const { result } = renderHook(() => useAudioPreview(100));
    await act(async () => result.current.toggle(3, "//b.ppy.sh/preview/3.mp3"));

    expect(FakeAudio.instances[0].src).toBe("https://b.ppy.sh/preview/3.mp3");
  });

  it("reports a reason instead of silently doing nothing when there is no audio", async () => {
    const { result } = renderHook(() => useAudioPreview(100));
    await act(async () => result.current.toggle(4, undefined));

    expect(FakeAudio.instances).toHaveLength(0);
    expect(result.current.playingId).toBeNull();
    expect(result.current.error).toMatch(/没有可用试听/);
  });

  it("clears the error once cleared by the ui", async () => {
    const { result } = renderHook(() => useAudioPreview(100));
    await act(async () => result.current.toggle(4, undefined));
    act(() => result.current.clearError());
    expect(result.current.error).toBeNull();
  });

  it("stops playback on unmount so closing the panel does not leave audio running", async () => {
    const { result, unmount } = renderHook(() => useAudioPreview(100));
    await act(async () => result.current.toggle(1, "https://b.ppy.sh/preview/1.mp3"));
    unmount();
    expect(FakeAudio.instances[0].paused).toBe(true);
  });
});
