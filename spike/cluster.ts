// The search's hands on a real cluster, through vx. Needs vx on the PATH, VIRTAX_API and VIRTAX_API_KEY.
import { execFile } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";
import type { Cluster, Look, Source } from "./search.ts";

type Made = Source & { id: string; extra: string };
type Failure = Error & { status?: number | string | null };
type Machine = { phase?: string; waiting?: string };

const IMAGE = process.env.IMAGE ?? "docker.io/library/busybox:1.37";
const DEADLINE = Number(process.env.DEADLINE ?? 40) * 1000;
const PAUSE = Number(process.env.PAUSE ?? 5) * 1000;

// vx waits have no deadline of their own, so every call has one here.
export const vx = (args: string[], seconds = 60) =>
  new Promise<string>((resolve, reject) => {
    execFile("vx", args, { timeout: seconds * 1000 }, (error, out, err) => {
      if (!error) return resolve(out);
      const said = err.split("\n").find((line) => line.startsWith("error:")) ?? err.trim();
      reject(Object.assign(new Error(error.killed ? `no answer in ${seconds} s: vx ${args.slice(0, 2).join(" ")}` : said || error.message), { status: error.code }));
    });
  });
const json = async (args: string[], seconds?: number) => {
  const end = args.includes("--") ? args.indexOf("--") : args.length; // what follows is the machine's own command
  return JSON.parse(await vx(args.toSpliced(end, 0, "--json"), seconds));
};
const made = async (args: string[], seconds?: number): Promise<string> => (await json(args, seconds)).id;
const quiet = (args: string[]) => vx(args).catch(() => {});
const inside = (machine: string, ...command: string[]) => vx(["machine", "exec", "--no-terminal", machine, "--", ...command], 20);

export async function connect(tag = `hunt-${process.pid}`): Promise<Cluster<Made> & { close(): Promise<void> }> {
  const net = await made(["network", "create", "--name", `${tag}-net`]);
  const isolated = await made(["network", "create", "--name", `${tag}-isolated`]);
  const image = await made(["disk", "from-image", IMAGE, "--name", `${tag}-image`]);
  await vx(["disk", "wait", image], 120);

  const copy = async (disk: string, name: string) => {
    const id = await made(["disk", "copy", disk, "--name", name]);
    await vx(["disk", "wait", id], 60);
    return id;
  };
  const drop = async (machine: string) => {
    await quiet(["machine", "stop", machine, "--force", "--wait"]);
    await quiet(["machine", "remove", machine, "--disks", "all"]);
  };

  return {
    async start() {
      const boot = await copy(image, `${tag}-boot`);
      // Made now: making it when it is plugged in would put seconds between a capture and the plug.
      const extra = await made(["disk", "create", "64M", "--name", `${tag}-extra`]);
      await vx(["disk", "wait", extra]);
      const id = await made([
        "machine", "create", boot, "--name", tag, "--net", `eth0=${net}`, "--memory", "256M", "--wait",
        "--", "sleep", "999999",
      ], 120);
      const write = async (value: number) => {
        for (let tries = 1; ; tries++) {
          try {
            return await inside(id, "sh", "-c", `echo ${value} >/proof && sync`);
          } catch (error) {
            if (tries === 3) throw error;
            await sleep(1000);
          }
        }
      };
      await write(0);
      return {
        id, extra, write,
        capture: () => made(["machine", "capture", id, "--name", `${tag}-point`]),
        plug: () => vx(["machine", "plug", id, "block", "extra", extra]),
        unplug: () => vx(["machine", "unplug", id, "extra"]),
        pause: () => sleep(PAUSE),
        async hibernate() {
          await vx(["machine", "hibernate", id, "--wait"]);
          try {
            await vx(["machine", "wake", id, "--wait"]);
          } catch (error) {
            const { waiting }: Machine = await json(["machine", "get", id]).catch(() => ({}));
            throw Object.assign(new Error(waiting ?? (error as Error).message), { lost: true });
          }
        },
      };
    },

    // runs, with the last write it has | dead: ready, and no machine runs from it | failed: it says so | unclear: not the point's doing
    async check(point): Promise<Look> {
      try {
        await vx(["point", "wait", point], 120);
      } catch (error) {
        const { status, message } = error as Failure;
        return { state: status === undefined || status === null ? "unclear" : "failed", reason: message };
      }
      let fork: string;
      const copies: string[] = [];
      try {
        const blocks: string[] = [];
        let boot = "";
        for (const { name, disk } of (await json(["point", "get", point])).disks) {
          const id = await copy(disk, `${tag}-${name}`);
          copies.push(id);
          if (name === "boot") boot = id;
          else blocks.push("--block", `${name}=${id}`);
        }
        fork = await made([
          "machine", "create", boot, "--point", point, "--name", `${tag}-fork`, "--label", "drill=fork",
          "--net", `eth0=${isolated}`, "--egress", "eth0=none", ...blocks,
        ]);
      } catch (error) {
        for (const id of copies) await quiet(["disk", "remove", id]);
        return { state: "unclear", reason: `no machine was made: ${(error as Error).message}` };
      }
      try {
        const end = Date.now() + DEADLINE;
        let seen: Machine | undefined;
        do {
          seen = await json(["machine", "get", fork]).catch(() => seen);
          if (seen?.phase === "running") {
            const value = await inside(fork, "cat", "/proof").catch(() => "");
            if (/^\d+\s*$/.test(value)) return { state: "runs", value: Number(value) };
          }
          await sleep(1000);
        } while (Date.now() < end);
        const reason = seen?.waiting ?? `${seen?.phase ?? "unknown"}, and no reason is given`;
        return { state: /\b(room|capacity)\b/.test(reason) ? "unclear" : "dead", reason };
      } finally {
        await drop(fork);
      }
    },

    async dispose(source, points) {
      await drop(source.id);
      await quiet(["disk", "remove", source.extra]);
      await Promise.all(points.map((point) => quiet(["point", "remove", point])));
    },

    async close() {
      await quiet(["disk", "remove", image]);
      for (const id of [net, isolated]) await quiet(["network", "remove", id]);
    },
  };
}
