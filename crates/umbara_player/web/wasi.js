// The few system calls the player's C and C++ parts (Luau, and the C library under it) make,
// answered in the browser: the clocks, and text written to the console. There are no files
// and no environment.

let memory = null;

/** The player's memory, once it's loaded: the calls read and write there. */
export function setMemory(m) {
  memory = m;
}

const view = () => new DataView(memory.buffer);
const pending = ["", "", ""];
const decoder = new TextDecoder();

export function environ_get() {
  return 0;
}

export function environ_sizes_get(count, size) {
  const v = view();
  v.setUint32(count, 0, true);
  v.setUint32(size, 0, true);
  return 0;
}

// Clock 0 is the time of day; the others count from the page's start.
export function clock_time_get(id, _precision, out) {
  const ns =
    id === 0
      ? BigInt(Date.now()) * 1000000n
      : BigInt(Math.round(performance.now() * 1e6));
  view().setBigUint64(out, ns, true);
  return 0;
}

export function fd_close() {
  return 0;
}

// Every descriptor is a character device (the console).
export function fd_fdstat_get(_fd, out) {
  const v = view();
  v.setUint8(out, 2);
  v.setUint16(out + 2, 0, true);
  v.setBigUint64(out + 8, 0n, true);
  v.setBigUint64(out + 16, 0n, true);
  return 0;
}

// ESPIPE: the console can't seek.
export function fd_seek() {
  return 70;
}

// Whole lines to the console: stdout as logs, stderr as errors.
export function fd_write(fd, iovs, count, written) {
  const v = view();
  let total = 0;
  for (let i = 0; i < count; i++) {
    const ptr = v.getUint32(iovs + i * 8, true);
    const len = v.getUint32(iovs + i * 8 + 4, true);
    pending[fd] = (pending[fd] ?? "") + decoder.decode(new Uint8Array(memory.buffer, ptr, len));
    total += len;
  }
  let nl;
  while ((nl = pending[fd].indexOf("\n")) >= 0) {
    (fd === 2 ? console.error : console.log)(pending[fd].slice(0, nl));
    pending[fd] = pending[fd].slice(nl + 1);
  }
  v.setUint32(written, total, true);
  return 0;
}

export function proc_exit(code) {
  throw new Error(`the game stopped (exit code ${code})`);
}
