import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { desktopApi } from "../../shared/lib/tauri";
import type {
  SimilarityQueryRequest,
  SimilarityRecommendationRequest,
  SimilarityRuleset,
} from "../../shared/types/osu";

export function similarityIndexStatusKey(ruleset: SimilarityRuleset) {
  return ["similarity-index-status", ruleset] as const;
}

function recommendationPrefix(ruleset: SimilarityRuleset) {
  return ["similarity-recommendation", ruleset] as const;
}

export function similarityRecommendationKey(request: SimilarityRecommendationRequest, directory: string | null) {
  return [...recommendationPrefix(request.ruleset), directory, request] as const;
}

export function useSimilarityIndexStatus(ruleset: SimilarityRuleset) {
  const client = useQueryClient();
  const query = useQuery({
    queryKey: similarityIndexStatusKey(ruleset),
    queryFn: () => desktopApi.getSimilarityIndexStatus(ruleset),
    staleTime: 30_000,
    retry: false,
  });
  const configure = useMutation({
    mutationFn: (directory: string | null) => desktopApi.configureSimilarityIndex(ruleset, directory),
    onSuccess: (value) => {
      // 同一目录也可能已经替换了数据包。同步清除本模式的快速和完整推荐。
      client.removeQueries({ queryKey: recommendationPrefix(ruleset) });
      client.setQueryData(similarityIndexStatusKey(ruleset), value);
    },
  });
  return {
    ...query,
    isFetching: query.isFetching || configure.isPending,
    configure: configure.mutateAsync,
    revalidate: () => configure.mutate(query.data?.directory ?? null),
  };
}

export function useSimilarityQuery(ruleset: SimilarityRuleset) {
  return useMutation({
    mutationKey: ["similarity-query", ruleset],
    mutationFn: (request: SimilarityQueryRequest) =>
      desktopApi.querySimilarBeatmaps(request),
  });
}

export function useSimilarityRecommendation(ruleset: SimilarityRuleset) {
  return useMutation({
    mutationKey: recommendationPrefix(ruleset),
    mutationFn: (request: SimilarityRecommendationRequest) =>
      desktopApi.recommendSimilarBeatmaps(request),
  });
}
