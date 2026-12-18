import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { useAuthStatus } from "../features/auth/api";
import { LocalDatabaseGate } from "../features/local-database/DatabaseSetup";
import { localDatabaseKey, localDatabaseStatusOptions, useLocalDatabaseAction } from "../features/local-database/api";
import type { AuthStatus, LocalDatabaseStatus } from "../shared/types/osu";
import { isOnlineHome, startFrontendStartup } from "./startup";

const api = vi.hoisted(() => ({ getAuthStatus: vi.fn(), getLocalDatabaseStatus: vi.fn(), retryLocalDatabase: vi.fn() }));
vi.mock("../shared/lib/tauri", () => ({ desktopApi: api, isTauri: () => true }));

const connected: AuthStatus = {
  connected: true, credentials_configured: true, client_id: "fixture",
  callback_url: "http://localhost", user_id: 123, username: "Fixture",
};
const ready: LocalDatabaseStatus = {
  phase: "ready", directory: "fixture", recommended_directory: "fixture", database_uuid: "test",
  schema_version: 1, can_initialize: false, error: null,
};

function AuthProbe({ label }: { label: string }) {
  const auth = useAuthStatus();
  return <p>{label} {auth.data?.username ?? "pending"}</p>;
}

describe("main startup", () => {
  it("overlaps local probes and reuses authentication across the database gate", async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    window.history.replaceState(null, "", "#/collections");
    let resolveDatabase!: (status: LocalDatabaseStatus) => void;
    let resolveAuth!: (status: AuthStatus) => void;
    api.getLocalDatabaseStatus.mockReturnValue(new Promise((resolve) => { resolveDatabase = resolve; }));
    api.getAuthStatus.mockReturnValue(new Promise((resolve) => { resolveAuth = resolve; }));
    startFrontendStartup(client);
    expect(api.getLocalDatabaseStatus).toHaveBeenCalledTimes(1);
    expect(api.getAuthStatus).toHaveBeenCalledTimes(1);

    render(<QueryClientProvider client={client}>
      <AuthProbe label="feedback" />
      <LocalDatabaseGate><AuthProbe label="connected route" /></LocalDatabaseGate>
    </QueryClientProvider>);
    expect(screen.queryByText(/connected route/)).not.toBeInTheDocument();
    await act(async () => { resolveAuth(connected); });
    expect(await screen.findByText("feedback Fixture")).toBeInTheDocument();
    expect(screen.queryByText(/connected route/)).not.toBeInTheDocument();
    await act(async () => { resolveDatabase(ready); });
    expect(await screen.findByText("connected route Fixture")).toBeInTheDocument();
    expect(api.getLocalDatabaseStatus).toHaveBeenCalledTimes(1);
    expect(api.getAuthStatus).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["/", "", true],
    ["/online/beatmaps", "", true],
    ["/online/beatmaps", "?query=abc", false],
    ["/online/beatmaps", "?beatmap=123", false],
    ["/online/beatmaps", "?beatmapset=123", false],
    ["/collections", "", false],
  ])("selects trending prefetch only for a home route (%s%s)", (pathname, query, expected) => {
    expect(isOnlineHome(pathname, query)).toBe(expected);
  });

  it("keeps the recovered database status when an older read returns later", async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    let resolveOldRead!: (status: LocalDatabaseStatus) => void;
    const unavailable: LocalDatabaseStatus = { ...ready, phase: "error", error: { code: "UNAVAILABLE", message: "offline" } };
    api.getLocalDatabaseStatus.mockReturnValue(new Promise((resolve) => { resolveOldRead = resolve; }));
    api.retryLocalDatabase.mockResolvedValue(ready);
    client.setQueryData(localDatabaseKey, unavailable);
    const oldRead = client.fetchQuery({ ...localDatabaseStatusOptions(), staleTime: 0 }).catch(() => undefined);

    function Retry() {
      const retry = useLocalDatabaseAction();
      return <button onClick={() => retry.mutate({ kind: "retry" })}>{retry.isSuccess ? "Recovered" : "Retry"}</button>;
    }
    render(<QueryClientProvider client={client}><Retry /></QueryClientProvider>);
    fireEvent.click(screen.getByText("Retry"));
    expect(await screen.findByText("Recovered")).toBeInTheDocument();
    resolveOldRead(unavailable);
    await oldRead;
    expect(client.getQueryData(localDatabaseKey)).toEqual(ready);
  });
});
