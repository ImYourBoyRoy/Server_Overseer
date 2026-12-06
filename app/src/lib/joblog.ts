// Reading one job's output. The daemon answers in chunks (at most 2000 lines or 128 KiB each) and says `done` only
// when the job has ended AND nothing is left to read, so a reader keeps asking until a chunk is empty or done, never
// just once. Kept free of the Svelte store so it can be tested on its own.

/** The most lines of one job's output kept in memory (a long upgrade prints thousands). */
export const LOG_CAP = 20_000;
/** The most chunks asked for in one pass, so a huge backlog is read over several polls instead of one long loop. */
export const MAX_CHUNKS_PER_PASS = 40;

export interface LogChunk {
  lines: string[];
  next: number;
  done: boolean;
}

/** Appends `lines` to `log`, dropping the oldest beyond `cap`; returns how many were dropped. */
export function appendCapped(log: string[], lines: readonly string[], cap = LOG_CAP): number {
  for (const line of lines) log.push(line);
  const over = Math.max(0, log.length - cap);
  if (over > 0) log.splice(0, over);
  return over;
}

/**
 * Reads from offset `from` until the log is drained: stops at a `done` chunk, an empty chunk, an offset that did not
 * move forward, `maxChunks`, a failed read (`read` returns null) or when `current()` turns false (the person chose
 * another job). `take` receives each chunk's lines and the offset after them, in order (a caller that keeps the offset updates it there, so a failure half way loses nothing). Returns the offset reached.
 */
export async function drainJobLog(
  read: (from: number) => Promise<LogChunk | null>,
  from: number,
  current: () => boolean,
  take: (lines: string[], next: number) => void,
  maxChunks = MAX_CHUNKS_PER_PASS,
): Promise<number> {
  let next = from;
  for (let i = 0; i < maxChunks; i += 1) {
    const chunk = await read(next);
    if (!chunk || !current()) return next;
    take(chunk.lines, chunk.next);
    const moved = chunk.next > next;
    next = chunk.next;
    if (chunk.done || chunk.lines.length === 0 || !moved) break;
  }
  return next;
}
