import { createContext, useContext, useLayoutEffect } from "react";
import type { BeatmapQuery, OsuClient } from "../../shared/types/osu";

export type StageMusicSource = {
  client: OsuClient;
  query: BeatmapQuery;
  resourceId?: string;
};

export const StageMusicSourceContext = createContext<((source: StageMusicSource | null) => void) | null>(null);

export function useStageMusicSource({ client, query, resourceId }: StageMusicSource) {
  const setSource = useContext(StageMusicSourceContext);
  useLayoutEffect(() => {
    setSource?.({ client, query, resourceId });
    return () => setSource?.(null);
  }, [client, query, resourceId, setSource]);
}
