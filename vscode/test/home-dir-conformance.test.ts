import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

import { agentConfigPath, resolveAgentHome } from "../src/core/first-run.js";

interface HomeVector {
  id: string;
  description: string;
  override: string | null;
  env: Record<string, string | null>;
  existing_dirs: string[];
  existing_files: string[];
  expected_read: string;
  expected_write: string;
  expected_source: string;
  expected_dual_home_notice: boolean;
}

interface VectorFile {
  version: number;
  vectors: HomeVector[];
}

const THIS_DIR = path.dirname(fileURLToPath(import.meta.url));
const VECTORS_PATH = path.resolve(THIS_DIR, "../../tests/conformance/home-dir-vectors.json");

function loadVectors(): HomeVector[] {
  const parsed = JSON.parse(fs.readFileSync(VECTORS_PATH, "utf8")) as VectorFile;
  expect(parsed.version).toBe(1);
  return parsed.vectors;
}

function substitute(value: string | null, absRoot: string): string | undefined {
  if (value === null) return undefined;
  if (value === "$ABS") return absRoot;
  if (value.startsWith("$ABS/")) return path.join(absRoot, ...value.slice("$ABS/".length).split("/"));
  return value;
}

function expectedPath(spec: string, userHome: string, absRoot: string): string {
  if (spec === "$ABS") return absRoot;
  if (spec.startsWith("$ABS/")) return path.join(absRoot, ...spec.slice("$ABS/".length).split("/"));
  if (spec === "") return userHome;
  return path.join(userHome, ...spec.split("/"));
}

describe("RM-7 home-dir conformance vectors", () => {
  for (const vector of loadVectors()) {
    it(vector.id, () => {
      const root = fs.mkdtempSync(path.join(os.tmpdir(), "zycode-home-vec-"));
      try {
        const userHome = path.join(root, "user");
        const absRoot = path.join(root, "abs");
        fs.mkdirSync(userHome, { recursive: true });
        fs.mkdirSync(absRoot, { recursive: true });

        for (const relDir of vector.existing_dirs) {
          fs.mkdirSync(path.join(userHome, ...relDir.split("/")), { recursive: true });
        }
        for (const relFile of vector.existing_files) {
          const full = path.join(userHome, ...relFile.split("/"));
          fs.mkdirSync(path.dirname(full), { recursive: true });
          fs.writeFileSync(full, "marker\n", "utf8");
        }

        const env: NodeJS.ProcessEnv = {};
        for (const [key, rawVal] of Object.entries(vector.env)) {
          const sub = substitute(rawVal, absRoot);
          if (sub !== undefined) env[key] = sub;
        }
        const override = substitute(vector.override, absRoot);

        const expectedRead = expectedPath(vector.expected_read, userHome, absRoot);
        const expectedWrite = expectedPath(vector.expected_write, userHome, absRoot);
        expect(expectedRead).toBe(expectedWrite);

        const res = resolveAgentHome(env, userHome, fs.existsSync, override);
        expect(res.readPath).toBe(expectedRead);
        expect(res.writePath).toBe(expectedWrite);
        expect(res.source).toBe(vector.expected_source);
        expect(res.dualHomeNotice).toBe(vector.expected_dual_home_notice);

        if (override === undefined) {
          expect(agentConfigPath(env, userHome, fs.existsSync)).toBe(path.join(expectedRead, "agent.toml"));
        }

        // Sticky-fallback invariant: resolving never silently creates ~/.zycode.
        if (!vector.existing_dirs.includes(".zycode")) {
          expect(fs.existsSync(path.join(userHome, ".zycode"))).toBe(false);
        }
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
      }
    });
  }
});
