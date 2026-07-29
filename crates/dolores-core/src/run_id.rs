pub const LEGACY_UNASSIGNED_RUN_ID: &str = "__legacy_unassigned__";

pub fn validate_runtime_run_id(run_id: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!run_id.trim().is_empty(), "run id must not be empty");
    anyhow::ensure!(
        run_id != LEGACY_UNASSIGNED_RUN_ID,
        "reserved legacy run id cannot be used for a live run"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_run_ids_reject_empty_and_reserved_values() {
        assert!(validate_runtime_run_id("").is_err());
        assert!(validate_runtime_run_id("  ").is_err());
        assert!(validate_runtime_run_id(LEGACY_UNASSIGNED_RUN_ID).is_err());
        assert!(validate_runtime_run_id("run-1").is_ok());
    }
}
