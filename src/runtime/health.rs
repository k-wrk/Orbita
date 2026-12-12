//! Subsystem health checks behind `/_orbita/ready`.
//!
//! The database and the queue register a probe when the application opens them, so readiness
//! reflects what the app really uses and an app with no database is not marked unready for lack
//! of one. The cache is always checked, because it always exists.

use std::sync::{Arc, Mutex};

type Probe = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

static PROBES: Mutex<Vec<(String, Probe)>> = Mutex::new(Vec::new());

/// One subsystem's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub up: bool,
    /// A short fact about a healthy subsystem (the cache driver, for example).
    pub info: Option<String>,
    /// Why it is down.
    pub error: Option<String>,
}

/// Registers (or replaces) the probe for `name`.
pub fn register(name: &str, probe: impl Fn() -> Result<(), String> + Send + Sync + 'static) {
    let mut probes = PROBES.lock().unwrap_or_else(|e| e.into_inner());
    probes.retain(|(n, _)| n != name);
    probes.push((name.to_string(), Arc::new(probe)));
}

/// Runs every probe and the built-in cache check, sorted by name.
pub fn check_all() -> Vec<Check> {
    // Clone the probes out so no lock is held while they run (a probe may block on I/O).
    let probes: Vec<(String, Probe)> = PROBES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(n, p)| (n.clone(), p.clone()))
        .collect();
    let mut out: Vec<Check> = probes
        .into_iter()
        .map(|(name, probe)| match probe() {
            Ok(()) => Check {
                name,
                up: true,
                info: None,
                error: None,
            },
            Err(e) => Check {
                name,
                up: false,
                info: None,
                error: Some(e),
            },
        })
        .collect();
    out.push(match super::cache::health_check() {
        Ok(driver) => Check {
            name: "cache".into(),
            up: true,
            info: Some(driver.to_string()),
            error: None,
        },
        Err(e) => Check {
            name: "cache".into(),
            up: false,
            info: None,
            error: Some(e),
        },
    });
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_probes_are_reported_and_replaced_by_name() {
        register("unit-health-a", || Ok(()));
        register("unit-health-b", || Err("boom".into()));
        let checks = check_all();
        let a = checks.iter().find(|c| c.name == "unit-health-a").unwrap();
        let b = checks.iter().find(|c| c.name == "unit-health-b").unwrap();
        assert!(a.up && a.error.is_none());
        assert!(!b.up && b.error.as_deref() == Some("boom"));
        assert!(checks.iter().any(|c| c.name == "cache" && c.up));

        register("unit-health-b", || Ok(()));
        let b = check_all()
            .into_iter()
            .find(|c| c.name == "unit-health-b")
            .unwrap();
        assert!(b.up, "re-registering replaces the probe");
    }
}
