export interface AgentAssets {
  version: string;
  tag: string;
  repository: string;
  pythonPackages: string[];
  targets: Record<
    string,
    {
      asset: string;
      size: number;
      sha256: string;
      program: string;
      /** The zycode-daemon of the same release (decision D8), when pinned. */
      daemon?: { asset: string; size: number; sha256: string; program: string };
      /** The pi-rust of the same release (`zycode.engine = rust`), when pinned. */
      rust?: { asset: string; size: number; sha256: string; program: string };
    }
  >;
}
export function pinnedAssets(
  current: AgentAssets,
  version: string,
  releaseAssets: { name: string; size: number; sha256: string }[],
): AgentAssets;
