import { waitFor } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { applyEntryTheme } from "./entryBootstrap";
import { setAppReducedMotion } from "./motionPreference";

afterEach(() => {
  setAppReducedMotion(false);
  delete document.documentElement.dataset.themeMode;
  delete document.documentElement.dataset.themePrimary;
  delete document.documentElement.dataset.themeSecondary;
});

it("initializes the window from the saved motion preference when no event arrives", async () => {
  applyEntryTheme(async () => ({ reduce_motion: true }), async () => () => {});
  await waitFor(() => expect(document.documentElement).toHaveClass("reduce-motion"));
});

it("keeps a newer broadcast when the settings snapshot is still loading", async () => {
  let receive: ((reduced: boolean) => void) | undefined;
  applyEntryTheme(
    async () => {
      receive?.(true);
      return { reduce_motion: false, theme_mode: "light", theme_primary: "blue", theme_secondary: "orange" };
    },
    async (listener) => {
      receive = listener;
      return () => {};
    },
  );

  await waitFor(() => expect(document.documentElement.dataset.themeMode).toBe("light"));
  expect(document.documentElement.dataset.themePrimary).toBe("blue");
  expect(document.documentElement.dataset.themeSecondary).toBe("orange");
  expect(document.documentElement).toHaveClass("reduce-motion");
  receive?.(false);
  expect(document.documentElement).not.toHaveClass("reduce-motion");
});
