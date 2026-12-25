import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const CLI = fileURLToPath(new URL("../src/cli.ts", import.meta.url));

function drill(...args: string[]) {
  return spawnSync(process.execPath, [CLI, ...args], { encoding: "utf8" });
}

test("a command that is not built yet never looks like a pass", () => {
  for (const command of ["hunt", "replay", "check"]) {
    const { status, stderr } = drill(command);
    assert.equal(status, 2, command);
    assert.match(stderr, /not built yet/);
  }
});

test("no command and an unknown command are usage errors", () => {
  assert.equal(drill().status, 2);
  const { status, stderr } = drill("hnut");
  assert.equal(status, 2);
  assert.match(stderr, /no command "hnut"/);
});

test("help is not an error", () => {
  const { status, stdout } = drill("--help");
  assert.equal(status, 0);
  assert.match(stdout, /^Usage: /);
});

test("the version comes from package.json", () => {
  const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
  assert.equal(drill("version").stdout.trim(), version);
});
