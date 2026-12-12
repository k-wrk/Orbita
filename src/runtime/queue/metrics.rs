//! Queue metrics for `/metrics`: counters of what this process ran, and the queue depth the
//! worker last measured.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

#[derive(Default)]
struct Totals {
    /// (queue, outcome) -> jobs. Outcomes: done, failed, retried.
    jobs: BTreeMap<(String, String), u64>,
    /// queue -> (count, seconds)
    duration: BTreeMap<String, (u64, f64)>,
    /// (queue, status) -> jobs in the store, as last measured.
    depth: BTreeMap<(String, String), i64>,
    /// queue -> age in seconds of the oldest ready job.
    oldest: BTreeMap<String, i64>,
}

fn totals() -> &'static Mutex<Totals> {
    static T: OnceLock<Mutex<Totals>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(Totals::default()))
}

pub fn finished(queue: &str, outcome: &str, took: Duration) {
    if let Ok(mut t) = totals().lock() {
        *t.jobs
            .entry((queue.to_string(), outcome.to_string()))
            .or_default() += 1;
        let d = t.duration.entry(queue.to_string()).or_default();
        d.0 += 1;
        d.1 += took.as_secs_f64();
    }
}

pub fn measured(queue: &str, st: &super::driver::QueueStats) {
    if let Ok(mut t) = totals().lock() {
        for (status, n) in [
            ("pending", st.pending),
            ("running", st.running),
            ("done", st.done),
            ("failed", st.failed),
        ] {
            t.depth.insert((queue.to_string(), status.to_string()), n);
        }
        t.oldest.insert(queue.to_string(), st.oldest_age);
    }
}

/// Prometheus text for the queue; empty when this process has not touched a queue.
pub fn render() -> String {
    let Ok(t) = totals().lock() else {
        return String::new();
    };
    if t.jobs.is_empty() && t.depth.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    out.push_str("# HELP orbita_queue_jobs Jobs in the queue store by status, as last measured by the worker\n");
    out.push_str("# TYPE orbita_queue_jobs gauge\n");
    for ((q, s), n) in &t.depth {
        out.push_str(&format!(
            "orbita_queue_jobs{{queue=\"{q}\",status=\"{s}\"}} {n}\n"
        ));
    }
    out.push_str("# HELP orbita_queue_oldest_job_age_seconds Age of the oldest ready job\n");
    out.push_str("# TYPE orbita_queue_oldest_job_age_seconds gauge\n");
    for (q, age) in &t.oldest {
        out.push_str(&format!(
            "orbita_queue_oldest_job_age_seconds{{queue=\"{q}\"}} {age}\n"
        ));
    }
    out.push_str("# HELP orbita_queue_jobs_processed_total Jobs this process ran, by outcome\n");
    out.push_str("# TYPE orbita_queue_jobs_processed_total counter\n");
    for ((q, o), n) in &t.jobs {
        out.push_str(&format!(
            "orbita_queue_jobs_processed_total{{queue=\"{q}\",outcome=\"{o}\"}} {n}\n"
        ));
    }
    out.push_str("# HELP orbita_queue_job_duration_seconds Time spent running jobs\n");
    out.push_str("# TYPE orbita_queue_job_duration_seconds summary\n");
    for (q, (n, secs)) in &t.duration {
        out.push_str(&format!(
            "orbita_queue_job_duration_seconds_sum{{queue=\"{q}\"}} {secs:.6}\n\
             orbita_queue_job_duration_seconds_count{{queue=\"{q}\"}} {n}\n"
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_jobs_and_depth_are_rendered() {
        finished("metrics_q", "done", Duration::from_millis(500));
        measured(
            "metrics_q",
            &super::super::driver::QueueStats {
                pending: 3,
                oldest_age: 7,
                ..Default::default()
            },
        );
        let text = render();
        assert!(text.contains("orbita_queue_jobs{queue=\"metrics_q\",status=\"pending\"} 3"));
        assert!(text.contains("orbita_queue_oldest_job_age_seconds{queue=\"metrics_q\"} 7"));
        assert!(
            text.contains(
                "orbita_queue_jobs_processed_total{queue=\"metrics_q\",outcome=\"done\"} 1"
            )
        );
        assert!(text.contains("orbita_queue_job_duration_seconds_count{queue=\"metrics_q\"} 1"));
    }
}
