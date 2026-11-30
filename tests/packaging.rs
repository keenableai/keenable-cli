//! Release packaging config: what dist builds and publishes, the GitHub
//! Action, and the hand-edited release workflow. `release.yml` is not
//! regenerated automatically (allow-dirty), so these guard the pieces a
//! careless regeneration or edit would drop. No network, no binary.

use std::path::Path;

fn read(rel: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel))
        .unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn dist() -> toml::Table {
    let config: toml::Table = toml::from_str(&read("dist-workspace.toml")).unwrap();
    config["dist"].as_table().expect("[dist]").clone()
}

fn strings(value: &toml::Value) -> Vec<String> {
    value
        .as_array()
        .expect("array")
        .iter()
        .map(|v| v.as_str().expect("string").to_string())
        .collect()
}

fn yaml(rel: &str) -> serde_yaml::Value {
    serde_yaml::from_str(&read(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

#[test]
fn windows_on_arm_is_built_on_a_windows_runner() {
    let dist = dist();
    assert!(strings(&dist["targets"]).contains(&"aarch64-pc-windows-msvc".to_string()));
    let runner = dist["github-custom-runners"]["aarch64-pc-windows-msvc"].as_str();
    assert!(
        runner.is_some_and(|r| r.starts_with("windows-")),
        "aarch64-pc-windows-msvc needs a Windows runner, got {runner:?}"
    );
    let ci = read(".github/workflows/ci.yml");
    assert!(
        ci.contains("--target aarch64-pc-windows-msvc"),
        "ci.yml must build aarch64-pc-windows-msvc on every PR"
    );
}

#[test]
fn archives_get_build_provenance() {
    assert_eq!(dist()["github-attestations"].as_bool(), Some(true));
    let release = yaml(".github/workflows/release.yml");
    let job = &release["jobs"]["build-local-artifacts"];
    let permissions = &job["permissions"];
    assert_eq!(permissions["id-token"].as_str(), Some("write"));
    assert_eq!(permissions["attestations"].as_str(), Some("write"));
    let attests = job["steps"].as_sequence().unwrap().iter().any(|step| {
        step["uses"]
            .as_str()
            .is_some_and(|u| u.starts_with("actions/attest-build-provenance@"))
    });
    assert!(
        attests,
        "build-local-artifacts has no attest-build-provenance step"
    );
}

/// The npm package is built and published to the registry as `keenable-cli`
/// (needs the NPM_TOKEN secret). `announce` waits for the publish job, and the
/// job skips a version that is already published, so a re-run is safe.
#[test]
fn npm_package_is_built_and_published() {
    let dist = dist();
    assert!(strings(&dist["installers"]).contains(&"npm".to_string()));
    assert_eq!(dist["npm-package"].as_str(), Some("keenable-cli"));
    assert!(strings(&dist["publish-jobs"]).contains(&"npm".to_string()));
    let release = yaml(".github/workflows/release.yml");
    let job = &release["jobs"]["publish-npm"];
    let script = format!("{:?}", job["steps"]);
    assert!(script.contains("npm publish --access public"), "{script}");
    assert!(script.contains("NPM_TOKEN"), "{script}");
    assert!(script.contains("npm view"), "{script}");
    let announce_needs = format!("{:?}", release["jobs"]["announce"]["needs"]);
    assert!(announce_needs.contains("publish-npm"), "{announce_needs}");
}

#[test]
fn the_action_takes_version_and_api_key_and_keeps_inputs_out_of_scripts() {
    let action = yaml("action.yml");
    assert_eq!(action["runs"]["using"].as_str(), Some("composite"));
    assert_eq!(
        action["inputs"]["version"]["default"].as_str(),
        Some("latest")
    );
    assert!(action["inputs"].get("api-key").is_some());
    let steps = action["runs"]["steps"].as_sequence().unwrap();
    for step in steps {
        let run = step["run"].as_str().unwrap_or("");
        // An input expanded inside a script is a shell injection: inputs go
        // through `env:` only.
        assert!(
            !run.contains("${{"),
            "a run: block expands an expression:\n{run}"
        );
        if let Some(uses) = step["uses"].as_str() {
            assert!(
                uses.starts_with("actions/"),
                "only actions/* is allowed, got {uses}"
            );
        }
    }
    let raw = read("action.yml");
    assert!(
        raw.contains("login --api-key -"),
        "the key must go in on stdin"
    );
    assert!(raw.contains("releases/latest/download"));
}

#[test]
fn the_action_workflow_uses_only_first_party_actions() {
    let workflow = yaml(".github/workflows/action.yml");
    for (_, job) in workflow["jobs"].as_mapping().unwrap() {
        for step in job["steps"].as_sequence().unwrap() {
            if let Some(uses) = step["uses"].as_str() {
                assert!(
                    uses == "./" || uses.starts_with("actions/"),
                    "only actions/* and the local action, got {uses}"
                );
            }
        }
    }
}

#[test]
fn the_container_runs_keenable_as_a_non_root_user() {
    let dockerfile = read("Dockerfile");
    assert!(dockerfile.contains("ENTRYPOINT [\"keenable\"]"));
    assert!(dockerfile.contains("USER nonroot"));
    assert!(dockerfile.contains("--locked"));
    let ignore = read(".dockerignore");
    assert!(ignore.lines().any(|l| l.trim() == "target/"));
}
