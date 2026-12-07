export function bundledPackages(inputs: readonly string[]): { name: string; dir: string }[];
export function buildNotices(): { text: string; python: number; npm: number };
export function daemonCrates(
  metadata: unknown,
  rootName?: string,
): { name: string; version: string; license: string; home: string; dir: string }[];
