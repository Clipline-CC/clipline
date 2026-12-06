//! Standalone isolated plugin worker (`clipline-plugin-host`) and its host
//! supervisor + Windows Job Object wrappers.

pub mod locate;
pub mod supervisor;
#[cfg(windows)]
pub mod windows;

pub use supervisor::{
    PluginSessionSpec, PluginSupervisor, SpawnedWorker, SupervisedStepOutput, SupervisorError,
    SupervisorStatus, SupervisorTimeouts, WorkerHandle, WorkerLauncher, WorkerLogCallback,
    WorkerLogEvent, MAX_STDERR_BYTES,
};

/// Compute the Windows `JOBOBJECT_CPU_RATE_CONTROL_INFORMATION.CpuRate` value
/// (in 1/100th-percent units of total system CPU, `1..=10000`) targeting 25% of
/// **one** logical core: `clamp(round(2500 / logical_cores), 1, 2500)`.
pub fn cpu_rate_for_logical_cores(logical_cores: u32) -> u32 {
    if logical_cores == 0 {
        return 2500;
    }
    let rounded = (2500u64 + (u64::from(logical_cores) / 2)) / u64::from(logical_cores);
    rounded.clamp(1, 2500) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_rate_targets_25_percent_of_one_core_across_core_counts() {
        let expected = [
            (1, 2500),
            (2, 1250),
            (3, 833),
            (4, 625),
            (6, 417),
            (8, 313),
            (12, 208),
            (16, 156),
            (24, 104),
            (32, 78),
            (64, 39),
            (128, 20),
            (256, 10),
            (5000, 1),
        ];
        for (cores, rate) in expected {
            assert_eq!(
                cpu_rate_for_logical_cores(cores),
                rate,
                "logical_cores={cores}"
            );
        }
    }
}
