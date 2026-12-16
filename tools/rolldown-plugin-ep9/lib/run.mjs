// The one child-process call of rolldown-plugin-ep9: runProcess starts `ep9c` (the plugin starts
// no other program). No shell; the program is an absolute path (a bare name is looked up on PATH
// here, never in the cwd of the run); stdin is closed at once (the plugin never gives ep9c a text,
// KR-2); a time limit that stops the child it started (only that child, by its handle); a size
// limit for the output.
import { execFile } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

/** The most bytes of stdout or of stderr that runProcess keeps; more stops the child. */
export const MAX_OUTPUT = 4 * 1024 * 1024;

/** True when `bin` is a path (it has a separator, or is absolute), not a bare program name. */
export function isPath(bin) {
  return bin.includes("/") || (process.platform === "win32" && bin.includes("\\")) || path.isAbsolute(bin);
}

/**
 * The program of the ep9c option: a path is made absolute from `cwd` (ep9c runs with cwd = the
 * build directory, so a relative path would be looked up there); a bare name stays a name
 * (runProcess looks it up with findProgram).
 */
export function programPath(bin, cwd = process.cwd()) {
  return isPath(bin) ? path.resolve(cwd, bin) : bin;
}

/**
 * The absolute path of the program `name` (a bare name, no separator) on PATH, or null. Only the
 * absolute folders of PATH are read, in order: an empty or relative entry is skipped, because the
 * run's cwd is the build directory (on Windows, libuv also looks in the cwd first, so this lookup
 * is done here). On Windows: the name as it is when it has an extension, then with .com and .exe
 * (the libuv order). On other hosts: a file that can be run.
 */
export function findProgram(name, env = process.env, platform = process.platform) {
  const win = platform === "win32";
  const tries = win ? [...(path.extname(name) !== "" ? [name] : []), `${name}.com`, `${name}.exe`] : [name];
  for (const dir of String(env.PATH ?? env.Path ?? "").split(win ? ";" : ":")) {
    if (dir === "" || !(win ? path.win32 : path.posix).isAbsolute(dir)) continue;
    for (const t of tries) {
      const p = path.join(dir, t);
      try {
        if (!fs.statSync(p).isFile()) continue;
        if (!win) fs.accessSync(p, fs.constants.X_OK);
        return p;
      } catch {
        // not there, or not a program: the next one
      }
    }
  }
  return null;
}

/**
 * Runs `bin` with `args` in `cwd`. `bin`: an absolute path; a path with a separator (made absolute
 * from the process directory); or a bare name (findProgram).
 *
 * Resolves `{ code, stdout, stderr }` when the child exits by itself (`code` is its exit code,
 * 0 or not). Rejects with an Error when the program is not found, the child cannot start, runs
 * longer than `timeoutMs` (the error says "time limit"), writes more than MAX_OUTPUT, or ends by
 * a signal.
 */
export function runProcess(bin, args, { cwd, timeoutMs }) {
  return new Promise((resolve, reject) => {
    const file = isPath(bin) ? path.resolve(bin) : findProgram(bin);
    if (file === null) {
      reject(new Error(`${bin} cannot start: not found in the absolute folders of PATH`));
      return;
    }
    let child;
    try {
      child = execFile(
        file,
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
