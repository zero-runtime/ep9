// The one child-process call of rolldown-plugin-ep9: runProcess starts `ep9c` (the plugin starts
// no other program). No shell; stdin is closed at once (the plugin never gives ep9c a text,
// KR-2); a time limit that stops the child it started (only that child, by its handle); a size
// limit for the output.
import { execFile } from "node:child_process";

/** The most bytes of stdout or of stderr that runProcess keeps; more stops the child. */
export const MAX_OUTPUT = 4 * 1024 * 1024;

/**
 * Runs `bin` with `args` in `cwd`.
 *
 * Resolves `{ code, stdout, stderr }` when the child exits by itself (`code` is its exit code,
 * 0 or not). Rejects with an Error when the child cannot start, runs longer than `timeoutMs`
 * (the error says "time limit"), writes more than MAX_OUTPUT, or ends by a signal.
 */
export function runProcess(bin, args, { cwd, timeoutMs }) {
  return new Promise((resolve, reject) => {
    let child;
    try {
      child = execFile(
        bin,
        args,
        {
          cwd,
          encoding: "utf8",
          maxBuffer: MAX_OUTPUT,
          timeout: timeoutMs,
          killSignal: "SIGKILL",
          windowsHide: true,
        },
        (err, stdout, stderr) => {
          if (!err) {
            resolve({ code: 0, stdout, stderr });
            return;
          }
          if (typeof err.code === "number") {
            resolve({ code: err.code, stdout, stderr });
            return;
          }
          let why;
          if (err.code === "ERR_CHILD_PROCESS_STDIO_MAXBUFFER") {
            why = `wrote more than ${MAX_OUTPUT} bytes of output; stopped`;
          } else if (err.killed) {
            // execFile stopped it: the time limit (the output limit has its own code above).
            why = `ran longer than the time limit of ${timeoutMs} ms; stopped`;
          } else if (err.signal) {
            why = `ended by signal ${err.signal}`;
          } else {
            why = `cannot start: ${err.message}`;
          }
          const tail = String(stderr || "").trim();
          reject(new Error(`${bin} ${why}${tail ? `: ${tail}` : ""}`));
        },
      );
    } catch (err) {
      reject(new Error(`${bin} cannot start: ${err.message}`));
      return;
    }
    // No input: an empty, closed stdin.
    child.stdin?.on("error", () => {});
    child.stdin?.end();
  });
}
