// The search against made-up clusters with known bugs. It says nothing about virtax itself.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { generate, hunt, rng, shrink, signature, trial, valid, type Cluster, type Look, type Op, type Source } from "./search.ts";

type History = (Op | number)[];
type Judge = (history: History, at: number) => Look | undefined;

// judge(history, at) says what a machine from the point captured at step `at` of the history does.
function madeUp(judge: Judge): Cluster & { live(): number } {
  const points = new Map<string, { history: History; at: number }>();
  let live = 0;
  return {
    live: () => live,
    async start() {
      live++;
      const history: History = [];
      const note = (op: Op) => async () => void history.push(op);
      return {
        write: async (value) => void history.push(value),
        capture: async () => { const id = `pnt_${points.size}`; points.set(id, { history, at: history.push("capture") - 1 }); return id; },
        plug: note("plug"), unplug: note("unplug"), hibernate: note("hibernate"), pause: note("pause"),
      };
    },
    async check(id) {
      const { history, at } = points.get(id)!;
      const value = history.slice(0, at).findLast((op) => typeof op === "number") ?? 0;
      return judge(history, at) ?? { state: "runs", value };
    },
    async dispose() { live--; },
  };
}
const count = (n: number) => () => n-- > 0;
const like2058: Judge = (history, at) =>
  history[at - 1] === "capture" && history[at + 1] === "plug"
    ? { state: "dead", reason: `the state has ${6 + (at % 2)} devices where the machine has 5` } : undefined;

test("a seed always gives the same sequences, and all of them can be carried out", () => {
  const some = (seed: number) => { const random = rng(seed); return Array.from({ length: 200 }, () => generate(random, 8)); };
  assert.deepEqual(some(7), some(7));
  assert.notDeepEqual(some(7), some(8));
  assert.ok(some(7).every(valid));
});

test("it finds a bug like #2058 without being told, and shrinks it to its three operations", async () => {
  for (const seed of [1, 2, 3, 4]) {
    const cluster = madeUp(like2058);
    const { bugs } = await hunt({ cluster, seed, length: 8, searching: count(120), shrinking: () => true });
    assert.equal(bugs.length, 1, `seed ${seed}`);
    assert.deepEqual(bugs[0].shortest, { sequence: ["capture", "capture", "plug"], minimal: true });
    assert.equal(cluster.live(), 0);
  }
});

test("a cluster without bugs gives no findings", async () => {
  const { bugs, points } = await hunt({ cluster: madeUp(() => undefined), seed: 1, length: 8, searching: count(100), shrinking: () => true });
  assert.deepEqual(bugs, []);
  assert.ok(points > 100);
});

test("a point that lost a write is a finding, one that says it failed or is unclear is not", async () => {
  const sequence: Op[] = ["write", "write", "capture"];
  const kinds = async (answer: Look) => (await trial(madeUp(() => answer), sequence)).findings.map((finding) => finding.kind);
  assert.deepEqual(await kinds({ state: "runs", value: 1 }), ["wrong-data"]);
  assert.deepEqual(await kinds({ state: "runs", value: 2 }), []);
  assert.deepEqual(await kinds({ state: "failed", reason: "x" }), []);
  assert.deepEqual(await kinds({ state: "unclear", reason: "no worker has room" }), []);
});

test("a point may hold a write made after it was asked for", async () => {
  const { findings } = await trial(madeUp(() => ({ state: "runs", value: 1 })), ["capture", "write"]);
  assert.deepEqual(findings, []);
});

test("a machine that does not wake is a finding, a refused operation is not", async () => {
  const breaking = (op: keyof Source, how?: object) => {
    const cluster = madeUp(() => undefined), start = cluster.start;
    cluster.start = async () => ({ ...(await start()), [op]: async () => { throw Object.assign(new Error("no"), how); } });
    return cluster;
  };
  assert.deepEqual((await trial(breaking("hibernate", { lost: true }), ["capture", "hibernate"])).findings.map((finding) => finding.kind), ["source-lost"]);
  assert.deepEqual((await trial(breaking("hibernate"), ["capture", "hibernate"])).findings, []);
  assert.deepEqual((await trial(breaking("plug"), ["capture", "plug"])).findings, []);
});

test("a failure that never comes again is not shrunk", async () => {
  let once = true;
  const cluster = madeUp(() => { if (once) { once = false; return { state: "dead", reason: "flaky" }; } return undefined; });
  const { bugs } = await hunt({ cluster, seed: 1, length: 8, searching: count(3), shrinking: () => true });
  assert.equal(bugs[0].repeats, false);
  assert.equal(bugs[0].shortest, undefined);
});

test("a cluster that stops making machines ends the search and keeps what was found", async () => {
  const cluster = madeUp(like2058), start = cluster.start;
  let starts = 0;
  cluster.start = () => (++starts > 60 ? Promise.reject(new Error("no worker has room")) : start());
  const { bugs, trials, errors } = await hunt({ cluster, seed: 1, length: 8, searching: () => true, shrinking: () => true });
  assert.equal(trials, 60);
  assert.equal(bugs.length, 1);
  assert.ok(errors.length >= 3);
});

test("shrinking stops when its time is over and says so", async () => {
  const sequence: Op[] = ["capture", "write", "write"];
  assert.deepEqual(await shrink(sequence, async () => true, () => true), { sequence, minimal: false });
});

test("ids and numbers do not make two failures of one", () => {
  const at = (reason: string) => signature({ kind: "dead-point", reason });
  assert.equal(at("mch_4e2d has 6 of 5"), at("mch_9a1c has 7 of 5"));
});

test("the hands on vx carry out every operation, against test/vx", () => {
  const dir = mkdtempSync(join(tmpdir(), "hunt-"));
  try {
    symlinkSync(join(import.meta.dirname, "../test/vx"), join(dir, "vx"));
    const out = execFileSync(process.execPath, [join(import.meta.dirname, "hunt.ts"), "replay", "write", "capture", "plug", "hibernate", "unplug", "pause", "capture"], {
      env: { ...process.env, PATH: `${dir}:${process.env.PATH}`, FAKE: "healthy", FAKE_DIR: dir, PAUSE: "0", DEADLINE: "1" }, encoding: "utf8",
    });
    assert.deepEqual(JSON.parse(out).findings, []);
    assert.deepEqual(JSON.parse(out).notes, []);
  } finally {
    rmSync(dir, { recursive: true });
  }
});
