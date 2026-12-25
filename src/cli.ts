import { readFileSync } from "node:fs";

export const EXIT = { ok: 0, found: 1, usage: 2, unproven: 3, broken: 70 } as const;

const PLANNED = ["hunt", "replay", "check"];

const USAGE = `Usage: node src/cli.ts COMMAND

  hunt      search for operations after which a ready point does not restore (not built yet)
  replay    run one sequence of operations (not built yet)
  check     check one point of your own (not built yet)
  version   print the version
  help      print this text
`;

export async function main(args: string[]): Promise<number> {
  const command = args[0];
  if (command === "help" || command === "--help") {
    process.stdout.write(USAGE);
    return EXIT.ok;
  }
  if (command === "version" || command === "--version") {
    const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
    console.log(version);
    return EXIT.ok;
  }
  if (command !== undefined && PLANNED.includes(command)) {
    console.error(`drill: ${command} is not built yet`);
  } else {
    process.stderr.write(command === undefined ? USAGE : `drill: no command ${JSON.stringify(command)}\n\n${USAGE}`);
  }
  return EXIT.usage;
}

if (import.meta.main) {
  try {
    process.exitCode = await main(process.argv.slice(2));
  } catch (error) {
    // Never 1: a broken tool must not look like a finding.
    console.error(error);
    process.exitCode = EXIT.broken;
  }
}
