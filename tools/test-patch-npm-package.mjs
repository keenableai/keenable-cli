#!/usr/bin/env node
// Tests for tools/patch-npm-package.mjs, on Linux and Windows (CI).
// Run: node tools/test-patch-npm-package.mjs (needs npm and network)
//
// The fixture is @keenable/cli 0.15.0 from npm: published by hand, so it is
// dist 0.31.0's package without the patch, and it installs a real binary.
import assert from "node:assert/strict";
import { execFile, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { createHash } from "node:crypto";
import { chmodSync, cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { lockDependencies, patch, patchPackage } from "./patch-npm-package.mjs";

const windows = process.platform === "win32";
const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dist = readFileSync(join(root, "dist-workspace.toml"), "utf8").match(/^cargo-dist-version = "(.*)"$/m)[1];
assert.equal(dist, "0.31.0", "dist changed: check that tools/patch-npm-package.mjs still matches its npm package, then update this version and the fixture");
assert.throws(() => patch("other text"), /has changed/);

const lockfile = JSON.parse(readFileSync(join(root, "tools", "npm-package", "package-lock.json"), "utf8"));
const same = lockfile.packages[""];
const other = { dependencies: { ...same.dependencies, "new-library": "^1.0.0" } };
const shrinkwrap = (root) => ({ lockfileVersion: 3, packages: { "": root } });
assert.throws(() => lockDependencies(shrinkwrap(other), lockfile, same), /have changed/);
assert.throws(() => lockDependencies(shrinkwrap(same), lockfile, other), /have changed/);
assert.deepEqual(lockDependencies(shrinkwrap(same), lockfile, same).packages, lockfile.packages);

const work = mkdtempSync(join(tmpdir(), "npm patch "));
const npm = (args, env = {}) =>
  promisify(execFile)("npm", args, { cwd: work, shell: windows, env: { ...process.env, ...env } });

// npm reads a package's npm-shrinkwrap.json only when a registry serves it.
const registry = createServer((request, response) => {
  const tarball = readFileSync(join(work, "patched.tar.gz"));
  if (request.url.endsWith(".tgz")) return response.end(tarball);
  const url = `http://127.0.0.1:${registry.address().port}`;
  const version = {
    ...JSON.parse(spawnSync("tar", ["-xOzf", "patched.tar.gz", "package/package.json"], { cwd: work, encoding: "utf8" }).stdout),
    _hasShrinkwrap: true,
    hasInstallScript: true,
    dist: { tarball: `${url}/cli.tgz`, integrity: `sha512-${createHash("sha512").update(tarball).digest("base64")}` },
  };
  response.end(JSON.stringify({ name: version.name, "dist-tags": { latest: version.version }, versions: { [version.version]: version } }));
});

try {
  await npm(["pack", "@keenable/cli@0.15.0"]);
  patchPackage(join(work, "keenable-cli-0.15.0.tgz"), join(work, "patched.tar.gz"));

  const temp = join(work, "First Last");
  mkdirSync(temp);
  writeFileSync(join(work, "package.json"), "{}");
  const env = { ...process.env, TEMP: temp, TMP: temp, TMPDIR: temp };
  await new Promise((resolve) => registry.listen(0, "127.0.0.1", resolve));
  await npm(["install", `--@keenable:registry=http://127.0.0.1:${registry.address().port}`, "@keenable/cli"], {
    ...env,
    NO_PROXY: "127.0.0.1",
    no_proxy: "127.0.0.1",
  });

  const pkg = join(work, "node_modules", "@keenable", "cli");
  // npm puts the libraries next to the package or inside it.
  const axios = createRequire(join(pkg, "binary-install.js"))("axios/package.json");
  const locked = lockfile.packages["node_modules/axios"].version;
  // npm 12 ignores the shrinkwrap, so it can install a newer one.
  assert.ok(axios.version.localeCompare(locked, "en", { numeric: true }) >= 0, `axios ${axios.version} is older than ${locked}`);
  const binary = join(pkg, "node_modules", ".bin_real", windows ? "keenable.exe" : "keenable");
  const run = (...args) => {
    const r = spawnSync(process.execPath, [join(pkg, "run-keenable.js"), ...args], { encoding: "utf8", env });
    return { code: r.status, text: r.stdout + r.stderr };
  };

  // Where npm blocks install scripts, this first run downloads the binary.
  assert.deepEqual(run("--version"), { code: 0, text: "keenable 0.15.0\n" });
  readFileSync(binary);
  assert.equal(run("no-such-command").code, 2);

  // The alias package keenable-cli runs the launcher by this path.
  const alias = join(work, "node_modules", "keenable-cli");
  cpSync(join(root, "npm", "keenable-cli"), alias, { recursive: true });
  const aliased = spawnSync(process.execPath, [join(alias, "run.js"), "--version"], { encoding: "utf8", env });
  assert.deepEqual([aliased.status, aliased.stdout], [0, "keenable 0.15.0\n"]);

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
  registry.close();
  registry.closeAllConnections();
  rmSync(work, { recursive: true, force: true });
}
