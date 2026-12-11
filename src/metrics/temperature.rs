use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use sysinfo::Components;

use super::MetricSink;

/// Builds stable, unique `sensor` labels for a slice of `(label, id)` pairs.
///
/// Unique labels are kept as-is. When multiple sensors share the same label,
/// each one is qualified with its hardware `id` when available so series do
/// not swap sensors if enumeration order changes; a numeric suffix is used
/// only as a fallback when no distinct `id` is available.
fn disambiguate_sensor_labels<'a>(items: &[(&'a str, Option<&'a str>)]) -> Vec<Cow<'a, str>> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (label, _) in items {
        *counts.entry(label).or_default() += 1;
    }

    let mut used = HashSet::with_capacity(items.len());
    items
        .iter()
        .map(|(label, id)| {
            let base: Cow<'a, str> = if counts.get(label).copied().unwrap_or(0) > 1 {
                match id.filter(|id| !id.is_empty()) {
                    Some(id) => Cow::Owned(format!("{label} ({id})")),
                    None => Cow::Borrowed(*label),
                }
            } else {
                Cow::Borrowed(*label)
            };

            if used.insert(base.as_ref().to_owned()) {
                return base;
            }
            let mut index = 2usize;
            loop {
                let candidate = format!("{base} #{index}");
                if used.insert(candidate.clone()) {
                    return Cow::Owned(candidate);
                }
                index += 1;
            }
        })
        .collect()
}

pub fn collect(components: &Components, sink: &mut MetricSink) {
    let descriptors: Vec<_> = components.iter().map(|c| (c.label(), c.id())).collect();
    let sensor_labels = disambiguate_sensor_labels(&descriptors);

    for (component, sensor) in components.iter().zip(sensor_labels.iter()) {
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
    fn test_disambiguate_uses_id_stably_across_order_changes() {
        let forward = disambiguate_sensor_labels(&[
            ("Composite", Some("hwmon0_temp1")),
            ("Composite", Some("hwmon1_temp1")),
            ("CPU", Some("hwmon2_temp1")),
        ]);
        let reversed = disambiguate_sensor_labels(&[
            ("Composite", Some("hwmon1_temp1")),
            ("Composite", Some("hwmon0_temp1")),
            ("CPU", Some("hwmon2_temp1")),
        ]);

        assert_eq!(
            forward,
            [
                "Composite (hwmon0_temp1)",
                "Composite (hwmon1_temp1)",
                "CPU",
            ]
        );
        assert_eq!(
            reversed,
            [
                "Composite (hwmon1_temp1)",
                "Composite (hwmon0_temp1)",
                "CPU",
            ]
        );
    }

    #[test]
    fn test_disambiguate_falls_back_to_numeric_suffix_without_id() {
        let labels = disambiguate_sensor_labels(&[
            ("Composite", None),
            ("Composite", None),
            ("Composite", None),
        ]);
        assert_eq!(labels, ["Composite", "Composite #2", "Composite #3"]);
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
