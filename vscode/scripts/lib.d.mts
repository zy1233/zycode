export const TARGETS: string[];
export function loadAssets(): {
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
};
export function readTarGzEntries(buffer: Buffer): { name: string; mode: number; data: Buffer }[];
export function readSingleTarGzFile(buffer: Buffer): { name: string; mode: number; data: Buffer };
export function readZip(buffer: Buffer): {
  name: string;
  mode: number | undefined;
  method: number;
  size: number;
  read(): Buffer;
}[];
export const DAEMON_RELEASE_ASSETS: Record<string, string>;
export const LAST_DAEMON_WITHOUT_AHP: string;
export const RUST_AGENT_RELEASE_ASSETS: Record<string, string>;
export const LAST_RELEASE_WITHOUT_RUST_AGENT: string;
export const EXTRA_PROGRAMS: { pin: "daemon" | "rust"; name: string; assets: Record<string, string>; after: string }[];
export const REMOTE_AGENT_HOST_PROPOSAL: string;
export function compareVersions(a: string, b: string): number;
