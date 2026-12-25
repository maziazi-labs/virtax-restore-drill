// The shared contract between the search and virtax. Only `virtax.ts` and `vx.ts` know virtax; everything else sees a
// `Cluster`, so it can be tested against a made-up one. Changing this file is a contract change: see docs/CONTRIBUTING.md.

/** Virtax said no, with a reason. Never a finding. */
export class Refused extends Error {
  override readonly name = "Refused";
}

/** No answer in time, while the API still answers. A finding. */
export class Stuck extends Error {
  override readonly name = "Stuck";
}

/** The source machine does not come back. A finding. */
export class Lost extends Error {
  override readonly name = "Lost";
}

/** No room, or the API does not answer. Says nothing about virtax, so the trial does not count. */
export class Unclear extends Error {
  override readonly name = "Unclear";
}

/** The numbers found in a machine. A file that is known not to exist is an empty list. */
export type Witness = { memory: number[]; disk: number[] };

/** What a fork of one point showed. */
export type Look =
  | { state: "runs"; seen: Witness }
  | { state: "dead"; reason: string } // virtax gave a reason
  | { state: "stuck"; reason: string } // a time limit, without a reason from virtax
  | { state: "failed"; reason: string } // the point itself says that it failed
  | { state: "unclear"; reason: string };

/** The machine that is captured. Every method can throw the four errors above. */
export interface Source {
  write(value: number): Promise<void>;
  /** Answers the ID of the point. */
  capture(): Promise<string>;
  plug(): Promise<void>;
  unplug(): Promise<void>;
  /** Hibernates and wakes. Answers true when the wake was slow. */
  hibernate(): Promise<boolean>;
  /** Waits 5 seconds. This is not `vx machine pause`. */
  pause(): Promise<void>;
  read(): Promise<Witness>;
}

export interface Cluster {
  /** Removes what trials left behind. Answers how many machines could not be removed. */
  clean(): Promise<number>;
  /** Makes a source machine that has written 0 and has been up for 5 seconds. */
  start(): Promise<Source>;
  look(point: string): Promise<Look>;
  close(): Promise<void>;
}
