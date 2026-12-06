// wasi.mjs - the few WASI functions the game's C library calls in the browser.
//
// The Lua engine (Luau, C++) is built against the WASI SDK's C library, which asks its host for
// a clock, an environment (none) and somewhere to write (the console). There are no files. build.sh
// points the game's import of "wasi_snapshot_preview1" at makeWasi(), giving it the game's memory.
const SUCCESS = 0;
const EBADF = 8;
const ESPIPE = 70;

export function makeWasi(memory) {
  const view = () => new DataView(memory().buffer);
  const decoder = new TextDecoder();
  const pending = { 1: "", 2: "" }; // stdout, stderr: written to the console a line at a time
  return {
    environ_get: () => SUCCESS,
    environ_sizes_get(countAt, sizeAt) {
      const v = view();
      v.setUint32(countAt, 0, true);
      v.setUint32(sizeAt, 0, true);
      return SUCCESS;
    },
    // Clock 0 is the wall clock, the others count from the page's start; both in nanoseconds.
    clock_time_get(id, _precision, timeAt) {
      const ms = id === 0 ? Date.now() : performance.now();
      view().setBigUint64(timeAt, BigInt(Math.round(ms * 1e6)), true);
      return SUCCESS;
    },
    fd_close: () => SUCCESS,
    // stdin, stdout and stderr are character devices with no rights to speak of; nothing else exists.
    fd_fdstat_get(fd, statAt) {
      if (fd > 2) return EBADF;
      const v = view();
      for (let i = 0; i < 24; i++) v.setUint8(statAt + i, 0);
      v.setUint8(statAt, 2); // a character device
      return SUCCESS;
    },
    fd_seek: () => ESPIPE,
    fd_write(fd, iovsAt, count, writtenAt) {
      if (fd !== 1 && fd !== 2) return EBADF;
      const v = view();
      let total = 0;
      for (let i = 0; i < count; i++) {
        const at = v.getUint32(iovsAt + 8 * i, true);
        const length = v.getUint32(iovsAt + 8 * i + 4, true);
        pending[fd] += decoder.decode(new Uint8Array(memory().buffer, at, length));
        total += length;
      }
      let end;
      while ((end = pending[fd].indexOf("\n")) >= 0) {
        (fd === 2 ? console.warn : console.log)(pending[fd].slice(0, end));
        pending[fd] = pending[fd].slice(end + 1);
      }
      v.setUint32(writtenAt, total, true);
      return SUCCESS;
    },
    proc_exit(code) {
      throw new Error(`The game stopped (exit ${code}).`);
    },
  };
}
