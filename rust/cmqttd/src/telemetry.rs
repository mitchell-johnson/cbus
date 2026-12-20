//! Optional OTLP traces. The batch processor exports off the PCI path.
use opentelemetry::{
    trace::{Span, Status, Tracer, TracerProvider},
    KeyValue,
};
use opentelemetry_sdk::{
    trace::{SdkTracer, SdkTracerProvider},
    Resource,
};
use std::{
    sync::OnceLock,
    time::{Duration, SystemTime},
};

static TRACER: OnceLock<SdkTracer> = OnceLock::new();

pub fn init() -> Option<SdkTracerProvider> {
    if std::env::var("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT")
        .unwrap_or_default()
        .is_empty()
    {
        return None;
    }
    let exporter = match opentelemetry_otlp::SpanExporter::builder()
        .with_http()
        .build()
    {
        Ok(exporter) => exporter,
        Err(e) => {
            tracing::warn!("CNI telemetry disabled: {e}");
            return None;
        }
    };
    let provider = SdkTracerProvider::builder()
        .with_resource(Resource::builder().with_service_name("cmqttd").build())
        .with_batch_exporter(exporter)
        .build();
    let _ = TRACER.set(provider.tracer("cbus.transport"));
    cbus_transport::flow::observe_with(record);
    event("cni.start");
    Some(provider)
}

pub fn event(name: &'static str) {
    record(name, "control", Duration::ZERO, 0, 0, Duration::ZERO);
}

fn record(
    name: &'static str,
    kind: &'static str,
    elapsed: Duration,
    window: usize,
    depth: usize,
    queued: Duration,
) {
    let Some(tracer) = TRACER.get() else { return };
    let end = SystemTime::now();
    let mut span = tracer
        .span_builder(name)
        .with_start_time(end - elapsed)
        .start(tracer);
    span.set_attribute(KeyValue::new(
        "cni.sweep_gap_ms",
        GAP.load(Ordering::Relaxed) as i64,
    ));
    span.set_attribute(KeyValue::new(
        "cni.window_cap",
        CAP.load(Ordering::Relaxed) as i64,
    ));
    if name == "cni.switch" {
        span.set_attribute(KeyValue::new("cni.delivery", kind));
        span.set_attribute(KeyValue::new("cni.elapsed_ms", elapsed.as_millis() as i64));
        if kind != "confirmed" {
            span.set_status(Status::error(kind));
        }
    } else if kind != "control" {
        span.set_attributes([
            KeyValue::new("cni.kind", kind),
            KeyValue::new("cni.window", window as i64),
            KeyValue::new("cni.queue_depth", depth as i64),
            KeyValue::new("cni.queue_ms", queued.as_millis() as i64),
            KeyValue::new("cni.elapsed_ms", elapsed.as_millis() as i64),
        ]);
    }
    if matches!(
        name,
        "cni.negative_ack"
            | "cni.timeout"
            | "cni.busy"
            | "cni.disconnect"
            | "cni.give_up"
            | "cni.confirmation_expired"
    ) {
        span.set_status(Status::error(name));
    }
    span.end_with_timestamp(end);
}

use std::sync::atomic::{AtomicU64, Ordering};
static GAP: AtomicU64 = AtomicU64::new(0);
static SUSPEND_UNTIL: AtomicU64 = AtomicU64::new(0);

fn epoch() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// Only pace the background sweep worker. Never change interactive flow control,
// post-command readback, retry timing or the set of requested blocks.
fn pacing(config: &str, now: u64) -> u64 {
    match config.trim() {
        "250" => 250,
        "500" => 500,
        value => {
            let Some(end) = value
                .strip_prefix("trial ")
                .and_then(|s| s.parse::<u64>().ok())
            else {
                return 0;
            };
            if end <= now || end - now > 4 * 86400 {
                return 0;
            }
            // Seven-minute blocks interleave treatments across the day.
            [0, 250, 500][((now / 420) % 3) as usize]
        }
    }
}

pub async fn load_pacing() {
    let Some(path) = std::env::var_os("CMQTTD_SWEEP_PACING_FILE") else {
        return;
    };
    let config = tokio::fs::read_to_string(path).await.unwrap_or_default();
    let now = epoch();
    let gap = if now < SUSPEND_UNTIL.load(Ordering::Relaxed) {
        0
    } else {
        pacing(&config, now)
    };
    GAP.store(gap, Ordering::Relaxed);
}

pub fn sweep_gap(count: usize) -> Duration {
    // Do not stretch discovery on large or unknown installations.
    if count > 8 {
        return Duration::ZERO;
    }
    Duration::from_millis(GAP.load(Ordering::Relaxed))
}

pub fn switch(outcome: &'static str, elapsed: Duration) {
    record("cni.switch", outcome, elapsed, 0, 0, Duration::ZERO);
    if outcome != "confirmed" && GAP.load(Ordering::Relaxed) > 0 {
        SUSPEND_UNTIL.store(epoch() + 3600, Ordering::Relaxed);
        GAP.store(0, Ordering::Relaxed);
        event("cni.suspended");
    }
}

static CAP: AtomicU64 = AtomicU64::new(4);

fn parse_limit(value: &str, now: u64) -> Option<usize> {
    let mut fields = value.split_whitespace();
    let cap = match fields.next()? {
        "1" => 1,
        "2" => 2,
        "4" => 4,
        _ => return None,
    };
    if let Some(end) = fields.next() {
        let end = end.parse::<u64>().ok()?;
        if end <= now || end - now > 900 || fields.next().is_some() {
            return None;
        }
    }
    Some(cap)
}

pub fn watch_window(gateway: std::sync::Arc<crate::gateway::Gateway>) {
    let Some(path) = std::env::var_os("CMQTTD_WINDOW_FILE") else {
        return;
    };
    tokio::spawn(async move {
        let mut last = None;
        let mut previous = std::sync::Weak::new();
        loop {
            let text = tokio::fs::read_to_string(&path).await.unwrap_or_default();
            let cap = parse_limit(&text, epoch());
            let client = gateway.pci().await;
            let current = std::sync::Arc::downgrade(&client);
            if cap != last || (cap.is_some() && !current.ptr_eq(&previous)) {
                client.set_window_limit(cap);
                CAP.store(cap.unwrap_or(4) as u64, Ordering::Relaxed);
                event("cni.window_change");
            }
            previous = current;
            last = cap;
            drop(client);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn window_limit_values_and_deadlines() {
        for bad in ["", "0", "3", "99", "2 x", "2 100", "2 1001", "1 200 extra"] {
            assert_eq!(parse_limit(bad, 100), None);
        }
        assert_eq!(parse_limit("1", 100), Some(1));
        assert_eq!(parse_limit("2 101", 100), Some(2));
        assert_eq!(parse_limit("4 1000", 100), Some(4));
    }
    #[test]
    fn bounds_and_expiry() {
        for config in ["", "0", "501", "trial 420", "trial 9999999", "trial x"] {
            assert_eq!(pacing(config, 420), 0);
        }
        assert_eq!(pacing("250\n", 0), 250);
        assert_eq!(pacing("500", 0), 500);
        for (now, want) in [
            (0, 0),
            (419, 0),
            (420, 250),
            (840, 500),
            (1260, 0),
            (1680, 0),
        ] {
            assert_eq!(pacing("trial 1680", now), want);
        }
    }
}
