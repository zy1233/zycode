export interface AgentAssets {
  version: string;
  tag: string;
  repository: string;
  pythonPackages: string[];
  targets: Record<string, { asset: string; size: number; sha256: string; program: string }>;
}
export function pinnedAssets(
  current: AgentAssets,
  version: string,
  releaseAssets: { name: string; size: number; sha256: string }[],
): AgentAssets;
