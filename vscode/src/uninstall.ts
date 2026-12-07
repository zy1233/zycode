// The `vscode:uninstall` hook (package.json): VS Code runs `node ./dist/uninstall.js` after it
// restarts following an uninstall of the extension. See src/core/uninstall.ts.

import { uninstallCleanUp, uninstallHomes } from "./core/uninstall.js";

try {
  for (const step of uninstallCleanUp(uninstallHomes())) {
    console.log(`zycode uninstall: ${step.home}: ahp.json ${step.optIn}, ahp.token ${step.token}`);
  }
} catch (error) {
  console.error(`zycode uninstall: ${error instanceof Error ? error.message : String(error)}`);
}
