//! Preserve the independent steps in a failure for both the CLI and the desktop.
use anyhow::Result;
use std::fmt;

#[derive(Debug)]
pub enum Step {
    Applied,
    Skipped,
    Failed(String),
    RolledBack,
}
#[derive(Debug, Default)]
pub struct Report {
    pub steps: Vec<(String, Step)>,
}

impl Report {
    pub(super) fn record(&mut self, label: &str, step: Step) {
        self.steps.push((label.into(), step));
    }
    pub(super) fn failed(&mut self, label: &str, error: &anyhow::Error) {
        self.record(label, Step::Failed(format!("{error:#}")));
    }
    pub(super) fn recovery(&mut self, label: &str, result: Result<()>) {
        match result {
            Ok(()) => self.record(label, Step::RolledBack),
            Err(e) => self.failed(&format!("Recovery of {label}"), &e),
        }
    }
    pub(super) fn finish(self, operation: &str) -> Result<()> {
        if self.steps.iter().any(|(_, s)| matches!(s, Step::Failed(_))) {
            return Err(anyhow::Error::new(self).context(format!("{operation} failed")));
        }
        Ok(())
    }
}
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, step) in &self.steps {
            match step {
                Step::Failed(e) => writeln!(f, "{name} failed. {e}")?,
                Step::RolledBack => writeln!(f, "{name} rolled back.")?,
                Step::Applied => writeln!(f, "{name} applied.")?,
                Step::Skipped => writeln!(f, "{name} skipped.")?,
            }
        }
        Ok(())
    }
}
impl std::error::Error for Report {}

#[test]
fn partial_success_still_fails_and_keeps_recovery_details() {
    let mut r = Report::default();
    r.record("Apache", Step::Applied);
    r.failed("MySQL", &anyhow::anyhow!("rejected"));
    r.recovery("Settings", Ok(()));
    let error = r.finish("Reload").unwrap_err();
    assert_eq!(error.downcast_ref::<Report>().unwrap().steps.len(), 3);
    assert!(format!("{error:#}").contains("rejected"));
}
