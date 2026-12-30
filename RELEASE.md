# Release Process

## TL;DR

```bash
tools/release.sh patch      # or minor (new features, or breaking: we stay below 1.0.0), or major
```

**First publish the docs changelog entry.** `changelog.mdx` in keenable-external-docs needs a heading that names the version, such as `**CLI 0.16.0: ...**`, live on https://docs.keenable.ai/changelog. Without it, **Cut release** stops before it pushes anything (`tools/check-docs-changelog.sh`). Prereleases don't need one.

It prints the next version and asks once. Then it runs on its own. **One approval:** when the release is built, your browser opens the run page (and macOS shows a notification): click **Review deployments → Approve**. That publishes the GitHub Release, the Homebrew formula and the npm package; the script then lands the Homebrew tap PR and prints where the release is. Users upgrade with `keenable update`, `brew update && brew upgrade keenable-cli` or `npm install -g @keenable/cli@latest`.

Don't use the **Release build (runs from the tag)** workflow's Run button to release. If a release run fails, open that run and use **Re-run failed jobs**, never **Re-run all jobs**: a full re-run rebuilds the archives with new checksums, which no longer match the published release (the Homebrew job then refuses to replace the formula branch, and `tools/release-tap-pr.sh` refuses to merge).

## Cutting a release (automated)

One command, from any machine with `gh` logged in:

```bash
tools/release.sh patch      # or minor, major, or an exact version like 0.6.0
```

It runs the **Cut release** workflow (bumps `Cargo.toml` + `Cargo.lock` on a `release/vX.Y.Z` branch and runs CI), opens the PR as you, waits for checks and the Qodo approval, squash-merges it, and waits for the release. The push to `main` tags `vX.Y.Z` and dispatches the release workflow below on that tag.

**You approve once while it waits.** The release workflow's `host` job (the GitHub Release), its `publish-homebrew-formula` job and its `publish-npm` job all use the protected `release` environment (reviewers: KGKallasmaa, ilya-bogin-keenable) and wait for it at the same moment, so one approval covers all three. The script (`tools/release-wait.sh`) opens the run page in your browser and notifies on macOS, once per approval (it asks again if a job still waits after you approved the others); `RELEASE_NO_OPEN=1` only prints the link. `tools/test-release-wait.sh` tests it, in CI's lint job.

**Homebrew goes through a tap PR.** The tap's `main` takes changes only through an approved PR (org ruleset `require-bridge-approval`), so the formula job pushes the new formula to a `keenable-cli-vX.Y.Z` branch on `keenableai/homebrew-tap`, and the script opens the tap PR as you, waits for its approval (keenable-review approves it) and squash-merges it. If the script stopped before that, run `tools/release-tap-pr.sh X.Y.Z`: it does the same for that version. It only merges a PR from the tap's own branch whose head commit changes nothing but `Formula/keenable-cli.rb`, and only once release vX.Y.Z is published and every `url` + `sha256` in that formula equals a published asset's download URL and SHA-256 digest (the formula job runs alongside the GitHub Release job, so its branch can exist when the release failed or was rebuilt). `tools/test-release-tap-pr.sh` tests it against a fake `gh`, in CI's lint job. Right after dist builds the formula, `tools/patch-homebrew-formula.mjs` fixes it (its comment lists the edits); `tools/test-patch-homebrew-formula.sh` installs the result with brew in CI's lint job, and fails when `cargo-dist-version` changes. Users upgrade with `brew update && brew upgrade keenable-cli`. Pass `--yes` to skip the confirmation, `--dry-run` to see the version only.

**npm goes through Trusted Publishing.** dist builds the package `@keenable/cli` with the other installers. It holds no binary: it downloads the archive for the user's platform from the GitHub Release. So `publish-npm` waits until the release is public with all its archives, then publishes with a short-lived OIDC credential; there is no npm token (`tools/release-npm-publish.sh`, tested by `tools/test-release-npm-publish.sh` in CI's lint job). A version already on npm is skipped, so **Re-run failed jobs** is safe. Prereleases go to the `next` dist-tag, and an older release published after a newer one to `old`. Right after dist builds the package, `tools/patch-npm-package.mjs` fixes its launcher (its comment lists the bugs), so npm and the GitHub Release get the same fixed file. It also puts the libraries that download the binary into the package, at the versions of `tools/npm-package/package-lock.json`. When `npm audit` reports one of them (CI's lint job runs it), run `npm update --package-lock-only` in that folder and commit the lockfile. Its test runs in CI on Linux and Windows, and fails when `cargo-dist-version` changes, so the edits are checked against the new launcher. If `publish-npm` failed, `tools/release.sh` stops before the Homebrew tap PR: re-run the failed job, then run `tools/release-tap-pr.sh X.Y.Z`.

One-time setup, by an owner of the `@keenable` npm scope (npm needs the package to exist before it can have a trusted publisher):

1. Publish the first version by hand: `npm publish ./keenable-cli-npm-package.tar.gz --access public`. For a version already released without the package, build it with `dist build --artifacts=global --tag=vX.Y.Z` (it lands in `target/distrib/`). For a later manual publish, use the tarball from the GitHub Release as it is: it is already patched. One you build with `dist` needs `tools/patch-npm-package.mjs` first.
2. On npmjs.com: `@keenable/cli` -> Settings -> Trusted publisher -> GitHub Actions, repository `keenableai/keenable-cli`, workflow `release.yml`, environment `release`, and allow `npm publish`.

**The alias `keenable-cli`** (`npm/keenable-cli/`) depends on `@keenable/cli@latest`, so a release never republishes it. It loads `run-keenable.js` from the main package: keep that file, or published aliases break (`tools/patch-npm-package.mjs` refuses a package without it). If the alias itself changes, bump its version and run `npm publish ./npm/keenable-cli --access public` by hand.

Without the script: Actions -> **Cut release** -> Run workflow, then open the PR from the `release/vX.Y.Z` branch yourself and merge it. The workflow doesn't open the PR itself: a PR authored by `github-actions[bot]` can't be approved by the approval bridge, which also runs as that bot.

No tokens: the workflow uses the default `GITHUB_TOKEN`, so `release.yml` has a hand-added `workflow_dispatch` trigger (`allow-dirty = ["ci"]` in `dist-workspace.toml`); it takes a required `tag` input and a `Resolve release tag` step in the `plan` job feeds every `--tag` (a dispatch from `main` is rejected); re-add both if you ever run `dist generate`. To start the release workflow for a tag whose run never started: `gh workflow run release.yml --ref v0.5.1 -f tag=v0.5.1`. For a run that failed, use **Re-run failed jobs** on it instead (see the TL;DR).

## Cutting a release (manual)

1. **Bump the version** in `Cargo.toml`:

   ```bash
   # Install cargo-edit if you don't have it: cargo install cargo-edit
   cargo set-version 0.2.0
   ```

2. **Commit and tag**:

   ```bash
   git add Cargo.toml Cargo.lock
   git commit -m "Release v0.2.0"
   git tag v0.2.0
   git push && git push --tags
   ```

3. **Watch the release workflow**: https://github.com/keenableai/keenable-cli/actions

The workflow will:
- Build binaries for macOS (Intel + Apple Silicon), Linux (x86_64 + ARM), Windows (x86_64)
- Generate shell and PowerShell installer scripts
- Create a GitHub Release with all artifacts and checksums
- Publish `@keenable/cli` to npm
- Push an updated Homebrew formula to a `keenable-cli-vX.Y.Z` branch of `keenableai/homebrew-tap` (the script turns it into a tap PR)

## Prerelease

Tag with a prerelease suffix to create a prerelease on GitHub (won't update Homebrew):

```bash
git tag v0.3.0-beta.1
git push --tags
```

## Regenerating CI

If you change `dist-workspace.toml`, regenerate the workflow:

```bash
dist generate
```

Then commit the updated `.github/workflows/release.yml`.
