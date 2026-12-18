import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { ModeProvider, useMode } from "./ModeContext";

function ModeProbe() {
  const { ruleset, rulesetResolved, resolveStartupRuleset, setRuleset } = useMode();
  return <>
    <output>{rulesetResolved ? ruleset : "waiting"}</output>
    <button onClick={() => resolveStartupRuleset("mania")}>Profile loaded</button>
    <button onClick={() => { setRuleset("taiko"); resolveStartupRuleset("mania"); }}>Select taiko as profile resolves</button>
    <button onClick={() => { resolveStartupRuleset(); resolveStartupRuleset("mania"); }}>Use fallback as profile resolves</button>
  </>;
}

describe("startup ruleset", () => {
  beforeEach(() => localStorage.clear());

  it("adopts the first valid profile mode without an earlier preference", () => {
    render(<ModeProvider><ModeProbe /></ModeProvider>);
    expect(screen.getByRole("status")).toHaveTextContent("waiting");
    fireEvent.click(screen.getByText("Profile loaded"));
    expect(screen.getByRole("status")).toHaveTextContent("mania");
  });

  it("keeps a user selection when a late profile arrives in the same render", () => {
    render(<ModeProvider><ModeProbe /></ModeProvider>);
    fireEvent.click(screen.getByText("Select taiko as profile resolves"));
    expect(screen.getByRole("status")).toHaveTextContent("taiko");
    expect(localStorage.getItem("opp.global-ruleset")).toBe("taiko");
  });

  it("can lock the fallback for the session without storing it as a preference", () => {
    render(<ModeProvider><ModeProbe /></ModeProvider>);
    fireEvent.click(screen.getByText("Use fallback as profile resolves"));
    expect(screen.getByRole("status")).toHaveTextContent("osu");
    expect(localStorage.getItem("opp.global-ruleset")).toBeNull();
  });
});
