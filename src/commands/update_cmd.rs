use axoupdater::AxoUpdater;

use crate::commands::search::handle_api_error;
use crate::daemon;
use crate::output::{Output, print_machine};
use crate::ui;
use crate::update::{self, CheckReport, InstallMethod};

/// An updater loaded with the Keenable installer's receipt, when that
/// receipt is for this executable. Only reads files; changes nothing.
fn installer_receipt() -> Option<AxoUpdater> {
    // The receipt name must equal the cargo-dist app name, i.e. the package name.
    let mut updater = AxoUpdater::new_for(env!("CARGO_PKG_NAME"));
    // Without the explicit executable check, a binary running outside the
    // receipt's install root gets Ok(None) from run() and would falsely
    // report "up to date".
    let ours = updater.load_receipt().is_ok()
        && updater
            .check_receipt_is_for_this_executable()
            .unwrap_or(false);
    ours.then_some(updater)
}

/// How this binary was installed. npm and Homebrew come first, as in
/// `update`, which refuses their installs whatever receipt is around.
pub(crate) fn install_method() -> InstallMethod {
    if let Some(method) = update::package_manager_install() {
        method
    } else if installer_receipt().is_some() {
        InstallMethod::Installer
    } else {
        InstallMethod::Other
    }
}

/// `keenable update --check`: report the current and latest versions and
/// how to update, without installing anything. `json` prints the report on
/// stdout; otherwise it goes to stderr for people.
pub async fn check(json: bool) {
    let output = if json { Output::Json } else { Output::Pretty };
    let lines = (!json).then(|| {
        ui::header("keenable update --check");
        ui::step("Checking for updates")
    });
    // Local file reads; done before the fetch so they run under the spinner.
    let method = install_method();
    let latest = update::fetch_latest_release().await;
    if let Some(lines) = lines {
        ui::step_done_replace("Checked for updates", lines);
    }
    let latest = match latest {
        Ok(latest) => latest,
        Err(e) => handle_api_error((*e, false), output),
    };
    update::record_latest_version(&latest);

    let report = CheckReport::new(update::current_version(), &latest, method);
    if json {
        print_machine(&report.to_value(), output);
        return;
    }
    print_report(&report);
}

fn print_report(report: &CheckReport) {
    let current = ui::one_line(&report.current);
    let latest = ui::one_line(&report.latest);
    if report.update_available {
        ui::warning(&format!(
            "A newer version is available: v{current} → v{latest}"
        ));
    } else {
        ui::success(&format!(
            "keenable is up to date (v{current}, latest v{latest})"
        ));
    }
    ui::sub_info(&format!(
        "Installed with: {}",
        match report.install_method {
            InstallMethod::Installer => "the Keenable installer",
            InstallMethod::Homebrew => "Homebrew",
            InstallMethod::Npm => "npm",
            InstallMethod::Other => {
                "another method (not the Keenable installer, Homebrew or npm)"
            }
        }
    ));
    // The command is printed either way, as the help text and docs promise
    // (`--json` always has `update_command` too), on a line of its own and
    // never wrapped, so it can be copied whole.
    ui::hint(match (report.install_method, report.update_available) {
        (InstallMethod::Other, _) => {
            "This binary can't update itself (no installer receipt for it). The installer puts \
             the latest release in $CARGO_HOME/bin (usually ~/.cargo/bin); if this copy is \
             elsewhere, remove it or put that directory first on PATH. Reinstall with:"
        }
        (_, true) => "Run:",
        (_, false) => "Update with:",
    });
    eprintln!("    {}", report.install_method.update_command());
    eprintln!();
}

fn bail_reinstall(msg: &str) -> ! {
    ui::error(msg);
    ui::hint(&format!("Reinstall with: {}", update::install_hint()));
    std::process::exit(1);
}

pub async fn update() {
    ui::header("keenable update");

    if let Some(method) = update::package_manager_install() {
        let name = if method == InstallMethod::Npm {
            "npm"
        } else {
            "Homebrew"
        };
        ui::error(&format!(
            "This keenable was installed via {name} and cannot self-update"
        ));
        ui::hint(&format!("Run: {}", update::install_hint()));
        std::process::exit(1);
    }

    let Some(mut updater) = installer_receipt() else {
        bail_reinstall(
            "This binary was not installed by the Keenable installer, so it cannot self-update",
        );
    };
    // The binary is the ground truth for the current version; the receipt
    // can lag behind it.
    if let Ok(version) = update::current_version().parse() {
        let _ = updater.set_current_version(version);
    }
    // The installer's own progress output would clash with our UI; errors
    // still surface through the Err branch below.
    updater.disable_installer_output();

    let lines = ui::step("Checking for updates");
    let outcome = updater.run().await;
    ui::step_done_replace("Checked for updates", lines);
    match outcome {
        Ok(Some(result)) => {
            // The daemon still runs the old binary; kill it so the next
            // command starts a fresh one.
            daemon::kill_daemon();
            ui::success(&format!(
                "Updated keenable v{} → v{}",
                update::current_version(),
                result.new_version
            ));
        }
        Ok(None) => {
            ui::success(&format!(
                "keenable is up to date (v{})",
                update::current_version()
            ));
        }
        Err(e) => bail_reinstall(&format!("Update failed: {}", e)),
    }
}
