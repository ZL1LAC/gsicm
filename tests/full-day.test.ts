import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { Engine } from "../server/engine.js";
import { Store } from "../server/store.js";
import { profileSchema, sourceSchema, type Job } from "../shared/types.js";

test("full day queues all 24 UTC hours and preserves single-run deduplication", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "gsicm-day-"));
  const store = new Store(root);
  // Keep jobs queued so the complete batch can be inspected without acquisition.
  class QueueOnlyEngine extends Engine {
    override async drain() {}
  }
  const engine = new QueueOnlyEngine(store, process.cwd());
  try {
    store.put("sources", "source", {
      ...sourceSchema.parse({
        id: "source",
        name: "Source",
        satellite: "Test",
        region: "Test",
        enabled: true,
        transport: "http",
        location: "https://example.com/{HH}.png",
        longitude: 0,
        attribution: "Test",
      }),
      validation: {
        compatible: true,
        at: new Date().toISOString(),
        message: "Test",
      },
    });
    store.put(
      "profiles",
      "profile",
      profileSchema.parse({
        id: "profile",
        name: "Profile",
        enabled: false,
        projection: "map",
        sourceIds: ["source"],
        underlay: "test.jpg",
      }),
    );
    for (const day of ["2026-02-30", "2026-13-01", "invalid", "2026-1-01"])
      assert.throws(() => engine.enqueueDay("profile", day), /valid UTC date/);
    assert.equal(store.list<Job>("jobs").length, 0);
    const jobs = engine.enqueueDay("profile", "2024-02-29");
    assert.equal(jobs.length, 24);
    assert.ok(jobs[0].batchId);
    assert.equal(new Set(jobs.map((job) => job.batchId)).size, 1);
    assert.ok(jobs.every((job) => job.batchDay === "2024-02-29"));
    assert.equal(new Set(jobs.map((job) => job.id)).size, 24);
    assert.deepEqual(
      jobs.map((job) => job.targetTime),
      Array.from(
        { length: 24 },
        (_, hour) => `2024-02-29T${String(hour).padStart(2, "0")}:00:00.000Z`,
      ),
    );
    assert.ok(jobs.every((job) => job.status === "queued"));
    assert.throws(
      () => engine.enqueueDay("profile", "2024-03-01"),
      /queued stitches/,
    );
    assert.ok(jobs.some((job) => job.id === engine.enqueue("profile").id));
    assert.equal(store.list<Job>("jobs").length, 24);
    engine.cancel(jobs[0].id);
    assert.equal(store.get<Job>("jobs", jobs[0].id)?.status, "cancelled");
    assert.equal(store.get<Job>("jobs", jobs[1].id)?.status, "queued");
  } finally {
    store.db.close();
    await rm(root, { recursive: true, force: true });
  }
});
