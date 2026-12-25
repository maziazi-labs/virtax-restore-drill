// The search itself, with nothing of vx in it: random operations on a machine, one rule about its points, and a shrinker.
//
// The rule: a point that says it is ready gives back a running machine, with everything written before it was asked for.
// A point that says it failed is honest, and breaks nothing.

export const OPS = ["write", "capture", "plug", "unplug", "hibernate", "pause"];

export function rng(seed) { // mulberry32
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const possible = (op, plugged) => (op === "plug" ? !plugged : op === "unplug" ? plugged : true);

export function valid(sequence) {
  let plugged = false;
  for (const op of sequence) {
    if (!OPS.includes(op) || !possible(op, plugged)) return false;
    if (op === "plug") plugged = true;
    if (op === "unplug") plugged = false;
  }
  return sequence.includes("capture");
}

// Every operation that is possible is equally likely: nothing here knows of any bug.
export function generate(random, length) {
  for (;;) {
    const sequence = [];
    let plugged = false;
    while (sequence.length < length) {
      const choices = OPS.filter((op) => possible(op, plugged));
      const op = choices[Math.floor(random() * choices.length)];
      if (op === "plug") plugged = true;
      if (op === "unplug") plugged = false;
      sequence.push(op);
    }
    if (sequence.includes("capture")) return sequence;
  }
}

// Two failures are the same one when they differ only in ids and numbers.
export const signature = (finding) =>
  `${finding.kind}: ${finding.reason.replace(/\b[a-z]{3}_[0-9A-Za-z]+\b/g, "ID").replace(/\d+/g, "N")}`;

// Runs one sequence on a new machine and judges every point it took.
export async function trial(cluster, sequence) {
  const findings = [], notes = [], points = [];
  let written = 0;
  const source = await cluster.start();
  try {
    for (const [step, op] of sequence.entries()) {
      try {
        if (op === "write") await source.write(++written);
        else if (op === "capture") {
          const least = written;
          points.push({ step, least, id: await source.capture() });
        } else await source[op]();
      } catch (error) {
        if (error.lost) {
          findings.push({ kind: "source-lost", step, reason: error.message });
          break;
        }
        notes.push({ step, op, refused: error.message });
      }
    }
    const checks = await Promise.all(points.map((point) => cluster.check(point.id)));
    for (const [i, { step, least }] of points.entries()) {
      const seen = checks[i];
      // vx answers a capture before the instant it is taken at, so it may hold later writes, never fewer.
      if (seen.state === "runs" && (seen.value < least || seen.value > written))
        findings.push({ kind: "wrong-data", step, reason: `has write ${seen.value}, not ${least} to ${written}` });
      else if (seen.state === "dead") findings.push({ kind: "dead-point", step, reason: seen.reason });
      else if (seen.state !== "runs") notes.push({ step, op: "check", [seen.state]: seen.reason });
    }
  } finally {
    await cluster.dispose(source, points.map((point) => point.id));
  }
  return { sequence, findings, notes };
}

// Takes away operations, large runs of them first, for as long as the same failure stays.
export async function shrink(sequence, fails, expired = () => false) {
  let best = sequence;
  for (let size = Math.max(1, best.length >> 1); size >= 1; ) {
    let smaller;
    for (let at = 0; at + size <= best.length; at++) {
      if (expired()) return { sequence: best, minimal: false };
      const candidate = best.toSpliced(at, size);
      if (valid(candidate) && (await fails(candidate))) {
        smaller = candidate;
        break;
      }
    }
    if (smaller) best = smaller;
    else size = size === 1 ? 0 : size >> 1;
  }
  return { sequence: best, minimal: true };
}

export async function hunt({ cluster, seed, length, searching, shrinking, attempts = 2, report = () => {} }) {
  const random = rng(seed);
  const found = new Map();
  const errors = [];
  let trials = 0, points = 0;
  while (searching() && errors.length < 3) {
    let result;
    try {
      result = await trial(cluster, generate(random, length));
    } catch (error) { // no machine to try it on: not a finding, and no reason to lose what was found
      errors.push(error.message);
      continue;
    }
    trials++;
    points += result.sequence.filter((op) => op === "capture").length;
    report(result);
    for (const finding of result.findings) {
      const key = signature(finding);
      if (!found.has(key)) found.set(key, { signature: key, trial: trials, found: result.sequence, reason: finding.reason });
    }
  }
  for (const bug of found.values()) {
    const fails = async (candidate) => {
      for (let i = 0; i < attempts; i++) {
        const again = await trial(cluster, candidate).catch((error) => {
          errors.push(error.message);
          return { sequence: candidate, findings: [], notes: [] };
        });
        report(again);
        if (again.findings.some((finding) => signature(finding) === bug.signature)) return true;
      }
      return false;
    };
    // One that never comes again is told as such, not shrunk to something that means nothing.
    bug.repeats = await fails(bug.found);
    if (bug.repeats) Object.assign(bug, { shortest: await shrink(bug.found, fails, () => !shrinking()) });
  }
  return { seed, trials, points, bugs: [...found.values()], errors };
}
