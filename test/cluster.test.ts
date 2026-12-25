import assert from "node:assert/strict";
import { test } from "node:test";
import { Lost, Refused, Stuck, Unclear } from "../src/cluster.ts";

test("the four errors are told apart by class and by name", () => {
  const kinds = [Refused, Stuck, Lost, Unclear];
  for (const Kind of kinds) {
    const error = new Kind("why");
    assert.equal(String(error), `${Kind.name}: why`);
    assert.deepEqual(kinds.filter((Other) => error instanceof Other), [Kind]);
  }
});
