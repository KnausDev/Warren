//! Health checks: are a project's containers and services really up?
//!
//! Compose: `docker compose ps` in the project's folder, on the computer
//! the containers run on. A `health_url`: `curl` on that same computer, so
//! `localhost` means the machine the action runs on.

use std::thread;
use std::time::{Duration, Instant};

use warren_core::model::{Action, ActionKind, Host};

use crate::error::PlatformError;
use crate::parse::{self, COMPOSE_PS, Health};
use crate::run;

/// How long one check may take.
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
/// How long containers must have been up before they count as started.
const SETTLE: Duration = Duration::from_secs(5);
/// How long a switch waits for new containers to come up.
const START_WAIT: Duration = Duration::from_secs(90);

/// How the action is doing now, or `None` when it has nothing to check.
pub fn check(action: &Action) -> Option<Health> {
    let containers = match &action.kind {
        ActionKind::Compose { dir } => Some(containers(&action.host, dir)),
        ActionKind::Service { .. } => None,
        _ => return None,
    };
    match (containers, &action.health_url) {
        (Some(health), _) if health != Health::Up => Some(health),
        (_, Some(url)) => Some(url_health(&action.host, url)),
        (containers, None) => containers,
    }
}

/// Waits after `docker compose up` until the containers run (and are
/// healthy, where they have a health check), and still run 5 s later. Fails when one exits or turns
/// unhealthy, with the last lines of its log. Still starting after the
/// wait is fine: the regular checks show it.
pub fn wait_for_containers(host: &Host, dir: &str) -> Result<(), PlatformError> {
    let started = Instant::now();
    let deadline = started + START_WAIT;
    loop {
        match containers(host, dir) {
            // A container that fails on start runs for a moment first.
            Health::Up if started.elapsed() < SETTLE => {
                thread::sleep(SETTLE.saturating_sub(started.elapsed()));
            }
            Health::Up => return Ok(()),
            Health::Down(reason) => {
                // Docker restarts some containers by itself; give them the
                // whole wait before calling it a failure.
                if reason.contains("restarting") && Instant::now() < deadline {
                    thread::sleep(Duration::from_secs(2));
                    continue;
                }
                let logs = parse::failing_service(&reason)
                    .and_then(|service| logs(host, dir, service))
                    .map(|l| format!(": {l}"))
                    .unwrap_or_default();
                return Err(PlatformError::Command {
                    what: "starting the containers".to_owned(),
                    detail: format!("{reason}{logs}"),
                });
            }
            Health::Starting(_) if Instant::now() < deadline => {
                thread::sleep(Duration::from_secs(2));
            }
            Health::Starting(_) => return Ok(()),
        }
    }
}

fn containers(host: &Host, dir: &str) -> Health {
    match run::shell(
        host,
        COMPOSE_PS,
        Some(dir),
        "checking the containers",
        CHECK_TIMEOUT,
    ) {
        Ok(output) => parse::compose_health(&output.stdout),
        Err(err) => Health::Down(format!("could not check: {err}")),
    }
}

fn logs(host: &Host, dir: &str, service: &str) -> Option<String> {
    let script = format!("docker compose logs --no-color --tail 4 {service}");
    let output = run::shell(host, &script, Some(dir), "reading the log", CHECK_TIMEOUT).ok()?;
    let last = parse::tail(&output.stdout, 4);
    (!last.is_empty()).then_some(last)
}

fn url_health(host: &Host, url: &str) -> Health {
    let sink = match host {
        Host::Local => "NUL",
        Host::Ssh(_) => "/dev/null",
    };
    // Double quotes work in both cmd and sh; a URL has none.
    let script = format!(
        "curl -s -o {sink} -w \"%{{http_code}}\" --max-time 5 \"{}\"",
        url.replace('"', "")
    );
    match run::shell(host, &script, None, "checking the address", CHECK_TIMEOUT) {
        Ok(output) => parse::http_health(url, output.stdout.trim()),
        // curl exits non-zero when nothing answers.
        Err(_) => Health::Down(format!("{url} does not answer")),
    }
}

/// Connects to `host` over SSH and says what it found, or why it failed.
pub fn check_host(host: &Host) -> Result<String, String> {
    match run::shell(
        host,
        &parse::host_check_script(),
        None,
        "connecting",
        CHECK_TIMEOUT,
    ) {
        Ok(output) => parse::host_check_words(&output.stdout),
        Err(err) => Err(err.to_string()),
    }
}
