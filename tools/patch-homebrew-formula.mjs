// Fix the Homebrew formula dist generates, in place:
//   - Linux downloads the musl archives. They are static, so they run on any
//     Linux; the gnu ones need the glibc of the build machine, 2.34 or newer
//     (CLI-10).
//   - The man pages go where `man keenable` looks, and bash, zsh and fish
//     completions are installed (CLI-37).
//   - `brew test` has something to run.
// Every edit must match the generated text exactly, so a dist upgrade that
// changes the formula fails the release here instead of shipping half fixed.
// Usage: node tools/patch-homebrew-formula.mjs <formula.rb> <folder with the archives>
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [formula, archives] = process.argv.slice(2);
if (!formula || !archives) {
  console.error("usage: patch-homebrew-formula.mjs <formula.rb> <folder with the archives>");
  process.exit(2);
}

let text = readFileSync(formula, "utf8");

function replaceOnce(pattern, replacement) {
  const found = text.match(new RegExp(pattern, "g"))?.length ?? 0;
  if (found !== 1) {
    throw new Error(`${formula}: expected ${pattern} once, found it ${found} times`);
  }
  text = text.replace(pattern, replacement);
}

for (const arch of ["aarch64", "x86_64"]) {
  const musl = `keenable-cli-${arch}-unknown-linux-musl.tar.gz`;
  const sha256 = createHash("sha256").update(readFileSync(join(archives, musl))).digest("hex");
  replaceOnce(
    new RegExp(`(url "[^"]*/)keenable-cli-${arch}-unknown-linux-gnu\\.tar\\.gz("\\s+sha256 ")[0-9a-f]{64}"`),
    (_, before, between) => `${before}${musl}${between}${sha256}"`,
  );
}

replaceOnce(
  /\n    install_binary_aliases!\n/,
  () => `
    install_binary_aliases!

    man1.install Dir["man/man1/*.1"]
    rm_r "man"
    generate_completions_from_executable(bin/"keenable", "completion")
`,
);

replaceOnce(
  /\n  end\nend\n$/,
  () => `
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/keenable --version")
    assert_match "complete", shell_output("#{bin}/keenable completion bash")
  end
end
`,
);

writeFileSync(formula, text);
