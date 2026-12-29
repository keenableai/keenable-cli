#!/usr/bin/env node
// Tests for tools/patch-npm-package.mjs, on Linux and Windows (CI).
// Run: node tools/test-patch-npm-package.mjs (needs npm and network)
//
// The fixture is @keenable/cli 0.15.0 from npm: published by hand, so it is
// dist 0.31.0's package without the patch, and it installs a real binary.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { bundleDependencies, patch, patchPackage } from "./patch-npm-package.mjs";

const windows = process.platform === "win32";
const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dist = readFileSync(join(root, "dist-workspace.toml"), "utf8").match(/^cargo-dist-version = "(.*)"$/m)[1];
assert.equal(dist, "0.31.0", "dist changed: check that tools/patch-npm-package.mjs still matches its npm package, then update this version and the fixture");
assert.throws(() => patch("other text"), /has changed/);

const lockfile = JSON.parse(readFileSync(join(root, "tools", "npm-package", "package-lock.json"), "utf8"));
const dependencies = lockfile.packages[""].dependencies;
assert.throws(() => bundleDependencies({ dependencies: { ...dependencies, other: "^1.0.0" } }, { dependencies }), /have changed/);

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
  // The project already has an old axios that fits dist's version range.
  npm(["install", "--ignore-scripts", "axios@1.13.5"], env);
  npm(["install", "--foreground-scripts", "./patched.tar.gz"], env);

  const pkg = join(work, "node_modules", "@keenable", "cli");
  for (const [path, { version }] of Object.entries(lockfile.packages).filter(([path]) => path)) {
    assert.equal(JSON.parse(readFileSync(join(pkg, path, "package.json"), "utf8")).version, version, path);
  }
  const binary = join(pkg, "node_modules", ".bin_real", windows ? "keenable.exe" : "keenable");
  const run = (...args) => {
    const r = spawnSync(process.execPath, [join(pkg, "run-keenable.js"), ...args], { encoding: "utf8", env });
    return { code: r.status, text: r.stdout + r.stderr };
  };

  // Where npm blocks install scripts, this first run downloads the binary.
  assert.deepEqual(run("--version"), { code: 0, text: "keenable 0.15.0\n" });
  readFileSync(binary);
  assert.equal(run("no-such-command").code, 2);

  // The alias package, installed globally on top of this patched package. Only
  // the alias itself gets a command there, not the package inside it.
  const source = join(work, "alias");
  cpSync(join(root, "npm", "keenable-cli"), source, { recursive: true });
  const alias = JSON.parse(readFileSync(join(source, "package.json"), "utf8"));
  assert.deepEqual(alias.dependencies, { "@keenable/cli": "latest" });
  alias.dependencies["@keenable/cli"] = `file:${join(work, "patched.tar.gz")}`;
  writeFileSync(join(source, "package.json"), JSON.stringify(alias));
  npm(["pack", "./alias"]);
  const prefix = join(work, "global");
  mkdirSync(join(prefix, "lib"), { recursive: true });
  npm(["install", "--global", `./keenable-cli-${alias.version}.tgz`], { ...env, npm_config_prefix: prefix });
  // The folder stays out of the command, where a shell would expand a `$` in it.
  const shim = windows ? ".\\keenable.cmd" : join(prefix, "bin", "keenable");
  const aliased = spawnSync(shim, ["--version"], { cwd: prefix, encoding: "utf8", shell: windows, env });
  assert.deepEqual([aliased.status, aliased.stdout], [0, "keenable 0.15.0\n"], aliased.stderr);

  // A main package that hides or lacks the file published aliases load is refused.
  const tar = (...args) => execFileSync("tar", args, { cwd: work });
  const refused = (why) => {
    tar("-czf", "broken.tgz", "package");
    assert.throws(() => patchPackage(join(work, "broken.tgz"), join(work, "out.tar.gz")), /keep that path/, why);
  };
  tar("-xzf", "keenable-cli-0.15.0.tgz");
  const manifest = join(work, "package", "package.json");
  const original = readFileSync(manifest, "utf8");
  for (const exports of ["./binary.js", ""]) {
    writeFileSync(manifest, JSON.stringify({ ...JSON.parse(original), exports }));
    refused(`exports ${JSON.stringify(exports)}`);
  }
  writeFileSync(manifest, original);
  const entry = join(work, "package", "run-keenable.js");
  rmSync(entry);
  refused("missing file");
  mkdirSync(entry);
  refused("a folder in its place");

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
