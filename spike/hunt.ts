#!/usr/bin/env node
// Looks for sequences of operations after which a ready point does not give its machine back.
//
//   node spike/hunt.ts search [--seed 1] [--seconds 480] [--length 8]
//   node spike/hunt.ts replay capture capture plug
//
// Exit 0: the search or replay was carried out, whatever it found. Exit 1: it could not be.
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { parseArgs } from "node:util";
import { connect } from "./cluster.ts";
import { hunt, trial, valid, type Op, type Result } from "./search.ts";

const { values, positionals: [mode, ...sequence] } = parseArgs({
  allowPositionals: true,
  options: {
    seed: { type: "string", default: "1" },
    seconds: { type: "string", default: "480" },
    length: { type: "string", default: "8" },
  },
});
const [seed, seconds, length] = [values.seed, values.seconds, values.length].map(Number) as [number, number, number];
const wrong = [seed, seconds, length].some((n) => !Number.isInteger(n) || n < 1);
if (wrong || (mode !== "search" && mode !== "replay") || (mode === "replay" && !valid(sequence))) {
  console.error("usage: hunt.ts search [--seed N] [--seconds N] [--length N] | hunt.ts replay OPERATION...");
  process.exit(2);
}

const report = (result: Result) => console.log(JSON.stringify(result));
const cluster = await connect();
try {
  if (mode === "replay") report(await trial(cluster, sequence as Op[]));
  else {
    const start = Date.now();
    const before = (limit: number) => () => Date.now() - start < limit * 1000;
    const result = await hunt({ cluster, seed, length, searching: before(seconds), shrinking: before(seconds + 480), report });
    mkdirSync("results", { recursive: true });
    writeFileSync(`results/hunt-${seed}.json`, `${JSON.stringify(result, null, 2)}\n`);
    const lines = [
      `### Seed ${seed}: ${result.trials} sequences, ${result.points} points, ${result.bugs.length} kinds of failure`,
      ...result.bugs.map((bug) =>
        `- **${bug.signature}**\n  - found in sequence ${bug.trial}: \`${bug.found.join(" ")}\`\n  - ` +
        (bug.shortest ? `shortest${bug.shortest.minimal ? "" : " so far"}: \`${bug.shortest.sequence.join(" ")}\`` : "did not come again")),
      ...result.errors.map((error) => `- not tried: ${error}`),
      "",
    ].join("\n");
    console.log(lines);
    if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${lines}\n`);
    if (result.trials === 0) process.exitCode = 1;
  }
} finally {
  await cluster.close();
}
