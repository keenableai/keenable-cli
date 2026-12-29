#!/usr/bin/env node
// Fix the launcher of dist's npm package: tools/patch-npm-package.mjs <in.tar.gz> <out.tar.gz>
//
// dist 0.31.0 writes binary-install.js, which starts the real binary. It
//   - prints the whole spawn error when the binary can't start, arguments (and
//     so an --api-key value) included;
//   - exits 0 when the binary was killed by a signal;
//   - breaks on Windows when the temp or install path has a space or npm runs
//     from PowerShell 7, and calls an install without a binary a success.
// dist also locks the libraries that download the binary (npm-shrinkwrap.json)
// to versions with known vulnerabilities, and npm 12 ignores that lock. This
// ships the versions of tools/npm-package/package-lock.json inside the package
// instead. To update them, run `npm update --package-lock-only` there.
//
// release.yml's build-global-artifacts job runs this (tools/release-npm-patch.sh). Every edit must
// match dist's text exactly once, so a dist upgrade that changes it fails here
// and in tools/test-patch-npm-package.mjs (CI) instead of losing a fix.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { copyFileSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const EDITS = [
  [
    `          error(result.error);
`,
    `          error(\`Could not start \${binPath}: \${result.error.code}\`);
`,
  ],
  [
    `        process.exit(result.status);
`,
    `        process.exit(
          result.signal
            ? 128 + (constants.signals[result.signal] || 0)
            : result.status,
        );
`,
  ],
  [`const { tmpdir } = require("os");`, `const { constants, tmpdir } = require("os");`],
  [
    `                  result = spawnSync("powershell.exe", [
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    \`& {
                        param([string]$LiteralPath, [string]$DestinationPath)
                        Expand-Archive -LiteralPath $LiteralPath -DestinationPath $DestinationPath -Force
                    }\`,
                    tempFile,
                    this.installDirectory,
                  ]);
`,
    `                  // The paths go through the environment: PowerShell would
                  // parse them as code after -Command.
                  result = spawnSync(
                    "powershell.exe",
                    [
                      "-NoProfile",
                      "-NonInteractive",
                      "-Command",
                      "$ErrorActionPreference = 'Stop'; Expand-Archive -LiteralPath $env:KEENABLE_NPM_ZIP -DestinationPath $env:KEENABLE_NPM_DEST -Force",
                    ],
                    {
                      env: {
                        ...process.env,
                        KEENABLE_NPM_ZIP: tempFile,
                        KEENABLE_NPM_DEST: this.installDirectory,
                        // PowerShell 7 puts its own modules here, and
                        // powershell.exe (5.1) can't run its Expand-Archive.
                        PSModulePath: undefined,
                      },
                    },
                  );
`,
  ],
  [
    `      .then(() => {
        if (!suppressLogs) {
          console.error(\`\${this.name} has been installed!\`);
`,
    `      .then(() => {
        if (!this.exists()) {
          throw new Error(\`\${this.filename} was unpacked without the binary\`);
        }
        if (!suppressLogs) {
          console.error(\`\${this.name} has been installed!\`);
`,
  ],
];

export function patch(source) {
  return EDITS.reduce((text, [from, to]) => {
    if (text.split(from).length !== 2) {
      throw new Error(`binary-install.js has changed; update the edit of:\n${from}`);
    }
    return text.replace(from, () => to);
  }, source);
}

const readJson = (...path) => JSON.parse(readFileSync(join(...path), "utf8"));

// Published keenable-cli aliases (npm/keenable-cli) take the latest
// @keenable/cli and require this file by path.
const ALIAS_ENTRY = "run-keenable.js";

function checkAliasEntry(pkg) {
  const { exports } = readJson(pkg, "package.json");
  // Node takes any `exports` but null as the full list of loadable paths.
  if (exports != null || !lstatSync(join(pkg, ALIAS_ENTRY), { throwIfNoEntry: false })?.isFile()) {
    throw new Error(`published keenable-cli aliases require("@keenable/cli/${ALIAS_ENTRY}"): keep that path`);
  }
}

// dist's package.json, with every library it needs marked as shipped inside.
export function bundleDependencies(manifest, ours) {
  assert.deepEqual(ours.dependencies, manifest.dependencies, "dist's npm dependencies have changed: update tools/npm-package");
  return { ...manifest, bundleDependencies: Object.keys(manifest.dependencies) };
}

// tar runs inside the archive's folder: GNU tar on Windows reads `C:` as a host.
const tar = (cwd, ...args) => execFileSync("tar", args, { cwd, stdio: ["ignore", "inherit", "inherit"] });

export function patchPackage(input, output) {
  const work = mkdtempSync(join(tmpdir(), "npm-package-"));
  try {
    const packed = join(work, "in.tar.gz");
    writeFileSync(packed, readFileSync(input));
    tar(work, "-xzf", "in.tar.gz");
    const launcher = join(work, "package", "binary-install.js");
    writeFileSync(launcher, patch(readFileSync(launcher, "utf8")));
    checkAliasEntry(join(work, "package"));
    const manifest = join(work, "package", "package.json");
    const ours = join(dirname(fileURLToPath(import.meta.url)), "npm-package");
    writeFileSync(manifest, JSON.stringify(bundleDependencies(readJson(manifest), readJson(ours, "package.json")), null, 2) + "\n");
    rmSync(join(work, "package", "npm-shrinkwrap.json"));
    const libraries = join(work, "libraries");
    mkdirSync(libraries);
    for (const file of ["package.json", "package-lock.json"]) copyFileSync(join(ours, file), join(libraries, file));
    // npm drops symlinks from a package, so no node_modules/.bin.
    execFileSync("npm", ["ci", "--ignore-scripts", "--no-bin-links", "--no-audit", "--no-fund", "--loglevel=error"], {
      cwd: libraries,
      shell: process.platform === "win32",
      stdio: ["ignore", "ignore", "inherit"],
    });
    rmSync(join(libraries, "node_modules", ".package-lock.json"));
    renameSync(join(libraries, "node_modules"), join(work, "package", "node_modules"));
    tar(work, "-czf", "out.tar.gz", "package");
    writeFileSync(output, readFileSync(join(work, "out.tar.gz")));
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [input, output] = process.argv.slice(2);
  if (!input || !output) {
    console.error("usage: tools/patch-npm-package.mjs <in.tar.gz> <out.tar.gz>");
    process.exit(2);
  }
  patchPackage(input, output);
  console.log(`Patched ${basename(input)} -> ${output}`);
}
