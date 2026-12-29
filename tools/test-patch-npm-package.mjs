#!/usr/bin/env node
// Tests for tools/patch-npm-package.mjs, on Linux and Windows (CI).
// Run: node tools/test-patch-npm-package.mjs (needs npm and network)
//
// The fixture is @keenable/cli 0.15.0 from npm: published by hand, so it is
// dist 0.31.0's package without the patch, and it installs a real binary.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { patch, patchPackage } from "./patch-npm-package.mjs";

const windows = process.platform === "win32";
const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dist = readFileSync(join(root, "dist-workspace.toml"), "utf8").match(/^cargo-dist-version = "(.*)"$/m)[1];
assert.equal(dist, "0.31.0", "dist changed: check that tools/patch-npm-package.mjs still matches its npm package, then update this version and the fixture");
assert.throws(() => patch("other text"), /has changed/);

const work = mkdtempSync(join(tmpdir(), "npm patch "));
const npm = (args, env = {}) =>
  execFileSync("npm", args, { cwd: work, shell: windows, stdio: ["ignore", "ignore", "inherit"], env: { ...process.env, ...env } });
try {
  npm(["pack", "@keenable/cli@0.15.0"]);
  patchPackage(join(work, "keenable-cli-0.15.0.tgz"), join(work, "patched.tar.gz"));

  const temp = join(work, "First Last");
  mkdirSync(temp);
  writeFileSync(join(work, "package.json"), "{}");
  const env = { ...process.env, TEMP: temp, TMP: temp, TMPDIR: temp };
  npm(["install", "--foreground-scripts", "./patched.tar.gz"], env);

  const pkg = join(work, "node_modules", "@keenable", "cli");
  const binary = join(pkg, "node_modules", ".bin_real", windows ? "keenable.exe" : "keenable");
  const run = (...args) => {
    const r = spawnSync(process.execPath, [join(pkg, "run-keenable.js"), ...args], { encoding: "utf8", env });
    return { code: r.status, text: r.stdout + r.stderr };
  };

  // Where npm blocks install scripts, this first run downloads the binary.
  assert.deepEqual(run("--version"), { code: 0, text: "keenable 0.15.0\n" });
  readFileSync(binary);
  assert.equal(run("no-such-command").code, 2);

  // The alias package, installed by npm: its command runs the published CLI.
  const alias = join(work, "alias");
  mkdirSync(alias);
  writeFileSync(join(alias, "package.json"), "{}");
  cpSync(join(root, "npm", "keenable-cli"), join(work, "alias-src"), { recursive: true });
  npm(["pack", "./alias-src"]);
  const { version } = JSON.parse(readFileSync(join(work, "alias-src", "package.json"), "utf8"));
  npm(["install", "--prefix", "alias", `./keenable-cli-${version}.tgz`]);
  const aliased = spawnSync("npm", ["exec", "--no", "--", "keenable", "--version"], { cwd: alias, encoding: "utf8", shell: windows });
  assert.match(aliased.stdout, /^keenable \d+\.\d+\.\d+\n$/, aliased.stderr);

  // A main package without the file that published aliases load is refused.
  const tar = (...args) => execFileSync("tar", args, { cwd: work });
  tar("-xzf", "keenable-cli-0.15.0.tgz");
  rmSync(join(work, "package", "run-keenable.js"));
  tar("-czf", "moved.tgz", "package");
  assert.throws(() => patchPackage(join(work, "moved.tgz"), join(work, "out.tar.gz")), /keep that path/);

  // A binary that can't start: the arguments must not reach the output.
  writeFileSync(binary, "not a program");
  if (!windows) chmodSync(binary, 0o644);
  const broken = run("login", "--api-key", "keen_SENTINEL");
  assert.equal(broken.code, 1);
  assert.match(broken.text, /Could not start/);
  assert.doesNotMatch(broken.text, /SENTINEL/);

  if (!windows) {
    writeFileSync(binary, "#!/bin/sh\nkill -9 $$\n");
    chmodSync(binary, 0o755);
    assert.equal(run("--version").code, 137);
  }
  console.log("patch-npm-package: all tests passed");
} finally {
  rmSync(work, { recursive: true, force: true });
}
