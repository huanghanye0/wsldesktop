use wsldesktop_core::telemetry::{HostCpuSample, ProcessCpuSample, TelemetryWorkload};

fn baseline_sample() -> HostCpuSample {
    HostCpuSample::new(
        100,
        40,
        vec![
            ProcessCpuSample::new(10, 1, TelemetryWorkload::Wsl, 10),
            ProcessCpuSample::new(20, 2, TelemetryWorkload::WslcSession("session-a".into()), 5),
        ],
    )
}

fn assert_rates(
    sample: &HostCpuSample,
    prev: Option<&HostCpuSample>,
    expected: (Option<f64>, Option<f64>, Option<f64>),
) {
    let rates = sample.percentages_since(prev);
    assert_eq!(
        (
            rates.host_percent(),
            rates.wsl_percent(),
            rates.wslc_percent()
        ),
        expected
    );
}

#[test]
fn cpu_percentages_wait_for_a_baseline_and_use_total_processor_time() {
    let before = baseline_sample();
    assert_rates(&before, None, (None, None, None));
    let after = HostCpuSample::new(
        200,
        60,
        vec![
            ProcessCpuSample::new(10, 1, TelemetryWorkload::Wsl, 30),
            ProcessCpuSample::new(
                20,
                2,
                TelemetryWorkload::WslcSession("session-a".into()),
                25,
            ),
        ],
    );
    assert_rates(&after, Some(&before), (Some(80.), Some(20.), Some(20.)));
}

#[test]
fn a_reused_process_id_does_not_inherit_cpu_time_from_the_previous_process() {
    let before = baseline_sample();
    let after = HostCpuSample::new(
        200,
        90,
        vec![
            ProcessCpuSample::new(10, 3, TelemetryWorkload::Wsl, 9000),
            ProcessCpuSample::new(
                20,
                2,
                TelemetryWorkload::WslcSession("session-a".into()),
                25,
            ),
        ],
    );
    assert_rates(&after, Some(&before), (Some(50.), None, Some(20.)));
}

#[test]
fn unchanged_or_regressed_system_counters_leave_cpu_unavailable() {
    let before = HostCpuSample::new(100, 40, Vec::new());
    for (total, idle) in [(100, 40), (99, 40), (200, 30), (200, 141)] {
        assert_rates(
            &HostCpuSample::new(total, idle, Vec::new()),
            Some(&before),
            (None, None, None),
        );
    }
}
