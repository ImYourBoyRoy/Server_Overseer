import assert from 'node:assert/strict';
import { test } from 'node:test';
import { appendCapped, drainJobLog, LOG_CAP, MAX_CHUNKS_PER_PASS } from './joblog.ts';
import type { LogChunk } from './joblog.ts';

/** A fake daemon log: `total` lines, handed out `size` at a time; `done` only once the job ended and nothing is left. */
function fakeLog(total: number, size: number, ended: boolean) {
  const asked: number[] = [];
  const read = async (from: number): Promise<LogChunk> => {
    asked.push(from);
    const lines = Array.from({ length: Math.max(0, Math.min(size, total - from)) }, (_, i) => `line ${from + i}`);
    const next = from + lines.length;
    return { lines, next, done: ended && next >= total };
  };
  return { read, asked };
}

test('a long log is drained over several chunks in one pass, in order, with nothing twice', async () => {
  const f = fakeLog(4500, 2000, true);
  const got: string[] = [];
  let next = 0;
  await drainJobLog(f.read, 0, () => true, (lines, n) => {
    got.push(...lines);
    next = n;
  });
  assert.deepEqual(f.asked, [0, 2000, 4000], 'it stops at the chunk that says done');
  assert.equal(got.length, 4500);
  assert.equal(got[0], 'line 0');
  assert.equal(got[4499], 'line 4499');
  assert.equal(next, 4500);
});

test('a running job with nothing new ends the pass after one empty read, and the next pass continues from the offset', async () => {
  const f = fakeLog(10, 2000, false);
  let next = 0;
  const take = (_: string[], n: number) => {
    next = n;
  };
  await drainJobLog(f.read, next, () => true, take);
  assert.deepEqual(f.asked, [0, 10], 'one read with lines, one empty read, then it waits for the next poll');
  await drainJobLog(f.read, next, () => true, take);
  assert.deepEqual(f.asked.slice(2), [10]);
});

test('a chunk that says done but still carries lines is taken in full; an offset that does not move ends the pass', async () => {
  const got: string[] = [];
  await drainJobLog(async () => ({ lines: ['a', 'b'], next: 2, done: true }), 0, () => true, (l) => got.push(...l));
  assert.deepEqual(got, ['a', 'b']);
  let calls = 0;
  await drainJobLog(async () => ((calls += 1), { lines: ['x'], next: 5, done: false }), 5, () => true, () => {});
  assert.equal(calls, 1, 'a daemon that never advances cannot make the reader loop');
});

test('one pass asks for a bounded number of chunks', async () => {
  const f = fakeLog(10_000_000, 10, false);
  await drainJobLog(f.read, 0, () => true, () => {});
  assert.equal(f.asked.length, MAX_CHUNKS_PER_PASS);
});

test('a reply that arrives after the person chose another job is dropped, and a failed read ends the pass', async () => {
  const got: string[] = [];
  let live = true;
  await drainJobLog(
    async (from) => {
      live = false;
      return { lines: ['late'], next: from + 1, done: false };
    },
    0,
    () => live,
    (l) => got.push(...l),
  );
  assert.deepEqual(got, [], 'nothing from the old job reaches the new log');
  let reads = 0;
  const next = await drainJobLog(async () => ((reads += 1), null), 7, () => true, () => {});
  assert.equal(reads, 1);
  assert.equal(next, 7, 'the offset is kept so the next poll resumes');
});

test('the in-memory log keeps the newest lines and counts what it dropped', () => {
  const log: string[] = [];
  assert.equal(appendCapped(log, ['a', 'b', 'c'], 5), 0);
  assert.equal(appendCapped(log, ['d', 'e', 'f', 'g'], 5), 2);
  assert.deepEqual(log, ['c', 'd', 'e', 'f', 'g']);
  const big: string[] = [];
  assert.equal(appendCapped(big, Array.from({ length: LOG_CAP + 7 }, (_, i) => String(i))), 7);
  assert.equal(big.length, LOG_CAP);
  assert.equal(big[0], '7');
});
