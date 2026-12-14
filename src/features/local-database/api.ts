import { queryOptions, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { desktopApi } from "../../shared/lib/tauri";
import { invalidateLocalLibraries } from "../local-analysis/indexCache";

export const localDatabaseKey = ["local-database"] as const;
const databaseMutationScope = { id: "local-database-action" };

export function localDatabaseStatusOptions() {
  return queryOptions({ queryKey: localDatabaseKey, queryFn: () => desktopApi.getLocalDatabaseStatus(), staleTime: Infinity, retryOnMount: false, networkMode: "always" });
}

export function useLocalDatabaseStatus() {
  return useQuery(localDatabaseStatusOptions());
}

type DatabaseAction =
  | { kind: "recommended"; directory: string }
  | { kind: "choose" | "locate"; directory: string }
  | { kind: "retry" };

export function useLocalDatabaseAction() {
  const queryClient = useQueryClient();
  return useMutation({
    scope: databaseMutationScope,
    mutationFn: async (action: DatabaseAction) => {
      if (action.kind === "retry") return desktopApi.retryLocalDatabase();
      if (action.kind === "recommended") return desktopApi.initializeLocalDatabase(action.directory);
      const selected = await desktopApi.chooseLocalDirectory(action.directory, "选择 OPP 本地数据库保存目录");
      if (!selected) return null;
      return action.kind === "locate"
        ? desktopApi.locateLocalDatabase(selected)
        : desktopApi.initializeLocalDatabase(selected);
    },
    onSuccess: async (status) => {
      if (!status) return;
      await Promise.all([
        queryClient.cancelQueries({ queryKey: localDatabaseKey, exact: true }),
        queryClient.cancelQueries({ queryKey: ["local-index-status"], exact: true }),
        queryClient.cancelQueries({ queryKey: ["local-beatmap-presence"] }),
      ]);
      queryClient.setQueryData(localDatabaseKey, status);
      void queryClient.invalidateQueries({ queryKey: ["local-index-status"] });
      void invalidateLocalLibraries(queryClient, ["stable", "lazer"]);
    },
    onError: () => { void queryClient.invalidateQueries({ queryKey: localDatabaseKey }); },
  });
}

export function useLocalLibraryStorage(enabled: boolean) {
  return useQuery({ queryKey: ["local-library-storage"], queryFn: desktopApi.getLocalLibraryStorageStatus, enabled, refetchInterval: 5000 });
}

export function useMigrateLocalLibrary() {
  const client = useQueryClient();
  return useMutation({ scope: databaseMutationScope, mutationFn: desktopApi.migrateLocalLibraryDatabase,
    onSuccess: (status) => {
      client.setQueryData(["local-library-storage"], status);
      void client.invalidateQueries({ queryKey: ["local-beatmap-presence"] });
      void client.invalidateQueries({ queryKey: ["local-index-status"] });
    },
  });
}
