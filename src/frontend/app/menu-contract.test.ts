import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "../../..");
const rustMenu = readFileSync(
  resolve(root, "rust/crates/amdl-app/src/menu.rs"),
  "utf8",
);
const desktopBridge = readFileSync(
  resolve(root, "src/frontend/app/desktop.ts"),
  "utf8",
);

test("native menu actions in Rust and the frontend bridge stay in sync", () => {
  const rustActions = new Set(
    [...rustMenu.matchAll(/pub const MENU_ACTION_\w+: &str = "([^"]+)";/g)].map((m) => m[1]),
  );
  const bridgeBlock = desktopBridge.slice(
    desktopBridge.indexOf("export const MENU_ACTION = {"),
    desktopBridge.indexOf("} as const;"),
  );
  const bridgeActions = new Set(
    [...bridgeBlock.matchAll(/^\s+\w+: "([^"]+)",/gm)].map((m) => m[1]),
  );
  assert.ok(rustActions.size >= 12, "expected Rust menu action constants");
  assert.deepEqual(
    [...bridgeActions].sort(),
    [...rustActions].sort(),
    "Rust menu.rs and frontend desktop.ts must declare the same action strings",
  );
});
