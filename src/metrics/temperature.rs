use std::{borrow::Cow, collections::HashSet};

use sysinfo::Components;

use super::MetricSink;

/// Returns `label` if unused, or appends ` #2`, ` #3`, ... until unique so
/// multiple sensors sharing a label do not produce duplicate time series.
fn unique_sensor_label<'a>(label: &'a str, used: &mut HashSet<String>) -> Cow<'a, str> {
    if used.insert(label.to_owned()) {
        return Cow::Borrowed(label);
    }
    let mut index = 2usize;
    loop {
        let candidate = format!("{label} #{index}");
        if used.insert(candidate.clone()) {
            return Cow::Owned(candidate);
        }
        index += 1;
    }
}

pub fn collect(components: &Components, sink: &mut MetricSink) {
    let mut used_labels = HashSet::new();
    for component in components {
        let sensor = unique_sensor_label(component.label(), &mut used_labels);
        let labels = [("sensor", sensor.as_ref())];

        if let Some(temp) = component.temperature() {
            sink.record_with("agemon_temperature_celsius", temp as f64, &labels);
        }

        if let Some(max) = component.max() {
            sink.record_with("agemon_temperature_highest_celsius", max as f64, &labels);
        }

        if let Some(critical) = component.critical() {
            sink.record_with(
                "agemon_temperature_critical_celsius",
                critical as f64,
                &labels,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use sysinfo::Components;

    use super::*;
    use crate::metrics::get_label_value;

    #[test]
    fn test_unique_sensor_label_disambiguates_duplicates() {
        let mut used = HashSet::new();
        assert_eq!(unique_sensor_label("Composite", &mut used), "Composite");
        assert_eq!(unique_sensor_label("Composite", &mut used), "Composite #2");
        assert_eq!(unique_sensor_label("Composite", &mut used), "Composite #3");
        assert_eq!(unique_sensor_label("CPU", &mut used), "CPU");
    }

    #[test]
    fn test_temperature_metrics_have_sensor_label() {
        let components = Components::new_with_refreshed_list().unwrap();
        let mut sink = MetricSink::new(1000, "testhost");
        collect(&components, &mut sink);
        let timeseries = sink.into_series();

        for ts in &timeseries {
            assert!(
                get_label_value(ts, "sensor").is_some(),
                "temperature metric missing sensor label"
            );
        }
    }
}
