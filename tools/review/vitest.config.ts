import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { configDefaults, defineConfig } from "vitest/config";

// The weekly retro is optional in a project that copies this package, and its test reads the
// workflow at import.
const retro = existsSync(new URL("../../.github/workflows/review-retro.yml", import.meta.url));

// Self-contained (no shared factory): this package rides along in repos that
// are not pnpm workspaces. Coverage is not thresholded here; the logic worth
// gating lives in the pure utils, and the `.script.ts` entrypoints are the
// argv/env/`gh` shell around it, where coverage would mean mocking GitHub.
export default defineConfig({
  resolve: {
    alias: {
      "@src": fileURLToPath(new URL("./src", import.meta.url)),
      "@test": fileURLToPath(new URL("./test", import.meta.url)),
    },
  },
  test: {
    globals: true,
    environment: "node",
    // Tests that spawn git and tsx outrun the 5 s default when several verifies share the machine.
    testTimeout: 30_000,
    include: ["test/**/*.test.ts"],
    exclude: [...configDefaults.exclude, ...(retro ? [] : ["test/integration/review-retro-workflow.test.ts"])],
  },
});
