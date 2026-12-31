//! The load of a node group's machines: keeps an hour of it per node, and lays it out in equal
//! steps for the graphs, whose axis has places instead of times.
use rs3_wire::generated::{HostGpuSnapshot, NodeLoad, NodeLoadReading, NodeLoadReadingResult as Outcome};
use serde_json::Value;

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
/// How often a node samples its load, and so how often it is worth asking.
pub const EVERY: i64 = 15 * SECOND;
const KEPT: i64 = 60 * MINUTE;
/// Samples further apart than this have a gap between them. One that is late or lost makes none.
const GAP: i64 = EVERY * 5 / 2;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Range {
    #[default]
    Short,
    Medium,
    Hour,
}

impl Range {
    pub const ALL: [(Range, &str); 3] = [(Range::Short, "5 min"), (Range::Medium, "15 min"), (Range::Hour, "1 h")];

    /// How many steps a graph has, and how long one lasts.
    fn steps(self) -> (usize, i64) {
        match self {
            Range::Short => (20, EVERY),
            Range::Medium => (60, EVERY),
            Range::Hour => (120, 2 * EVERY),
        }
    }
}

/// The steps all graphs show at once. They start at whole multiples of a step, so a value stays in
/// its step while time goes on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Window {
    pub count: usize,
    width: i64,
    first: i64,
}

impl Window {
    pub fn until(now: i64, range: Range) -> Self {
        let (count, width) = range.steps();
        Self { count, width, first: now.div_euclid(width) + 1 - count as i64 }
    }

    pub fn start(&self, step: usize) -> i64 {
        (self.first + step as i64) * self.width
    }

    pub fn length(&self) -> i64 {
        self.count as i64 * self.width
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Sample {
    at: i64,
    cpu: Option<f32>,
    memory: Option<f32>,
    /// Load and memory in use.
    gpus: Vec<[Option<f32>; 2]>,
}

/// One node as the panel knows it. Percentages throughout.
#[derive(Clone, Debug, Default)]
pub struct Machine {
    pub id: String,
    pub label: String,
    /// The latest answer. Kept while the node is away.
    pub load: Option<NodeLoad>,
    /// Why it did not answer last time.
    pub failure: Option<String>,
    received: i64,
    samples: Vec<Sample>,
}

/// A value for each step, `None` where nothing is known.
pub type Series = Vec<Option<f32>>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graphs {
    pub cpu: Series,
    pub memory: Series,
    pub gpus: Vec<Gpu>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub load: Series,
    pub memory: Series,
}

impl Machine {
    /// What to send with its id to get only what is new.
    pub fn cursor(&self) -> Option<(String, String)> {
        Some((self.id.clone(), self.load.as_ref()?.cursor.clone()))
    }

    /// Takes in an answer that arrived at `now`, by this device's clock.
    pub fn hear(&mut self, reading: NodeLoadReading, now: i64) {
        (self.id, self.label) = (reading.environment_id, reading.label);
        let mut load = match reading.result {
            Outcome::Ok(ok) => ok.load,
            Outcome::Unreachable(why) => return self.failure = Some(why.message),
            _ => return self.failure = Some("It answered in a way this app does not know. Update rs3.".into()),
        };
        if !load.continues {
            self.samples.clear();
        }
        self.samples.extend(std::mem::take(&mut load.samples).into_iter().map(|sample| Sample {
            at: now - sample.age_ms,
            cpu: sample.cpu.map(|cpu| cpu as f32),
            memory: Some(sample.memory as f32),
            gpus: sample.gpus.iter().map(|gpu| [0, 1].map(|part| gpu.get(part).and_then(Value::as_f64).map(|value| value as f32))).collect(),
        }));
        // Answers that took unequally long can cross.
        self.samples.sort_by_key(|sample| sample.at);
        self.samples.retain(|sample| sample.at >= now - KEPT - GAP);
        (self.failure, self.received, self.load) = (None, now, Some(load));
    }

    /// How old the latest figures are.
    pub fn age(&self, now: i64) -> Option<i64> {
        Some((now - self.received).max(0) + self.load.as_ref()?.now_age_ms)
    }

    pub fn graphs(&self, window: &Window) -> Graphs {
        let gpus = self.load.as_ref().map_or(0, |load| gpus(load).len());
        let gpu = |index: usize, part: usize| self.lay_out(window, |sample| *sample.gpus.get(index)?.get(part)?);
        Graphs {
            cpu: self.lay_out(window, |sample| sample.cpu),
            memory: self.lay_out(window, |sample| sample.memory),
            gpus: (0..gpus).map(|index| Gpu { load: gpu(index, 0), memory: gpu(index, 1) }).collect(),
        }
    }

    /// The average of each step's samples. A step without one lies between two that are near enough
    /// to join, or it is a gap.
    fn lay_out(&self, window: &Window, read: impl Fn(&Sample) -> Option<f32>) -> Series {
        let samples = &self.samples;
        (0..window.count)
            .map(|step| {
                let (from, to) = (window.start(step), window.start(step + 1));
                let first = samples.partition_point(|sample| sample.at < from);
                let next = samples.partition_point(|sample| sample.at < to);
                if first < next {
                    let values: Vec<f32> = samples[first..next].iter().filter_map(&read).collect();
                    return (!values.is_empty()).then(|| values.iter().sum::<f32>() / values.len() as f32);
                }
                let before = samples[..first].last()?;
                let Some(after) = samples.get(next) else {
                    return (from - before.at < GAP).then(|| read(before)).flatten();
                };
                let (a, b) = (read(before)?, read(after)?);
                let part = ((from + to) / 2 - before.at) as f32 / (after.at - before.at) as f32;
                (after.at - before.at < GAP).then_some(a + (b - a) * part)
            })
            .collect()
    }
}

pub fn gpus(load: &NodeLoad) -> &[HostGpuSnapshot] {
    load.now.gpus.as_deref().unwrap_or_default()
}

/// The parts of a series without a gap, to be drawn as a line each.
pub fn lines(series: &[Option<f32>]) -> Vec<std::ops::Range<usize>> {
    let mut start = 0;
    let runs = series.chunk_by(|a, b| a.is_some() == b.is_some()).map(|run| {
        let range = start..start + run.len();
        start = range.end;
        range
    });
    runs.filter(|run| series[run.start].is_some()).collect()
}

/// `43%`, or a dash for what is not known.
pub fn percent(value: Option<f32>) -> String {
    value.map_or("–".into(), |value| format!("{value:.0}%"))
}

/// How much of something is in use, in percent.
pub fn share(used: Option<i64>, total: Option<i64>) -> Option<f32> {
    Some((used? as f64 / total.filter(|total| *total > 0)? as f64 * 100.) as f32)
}

fn size(bytes: i64, unit: f64) -> String {
    let size = bytes as f64 / unit;
    // The web rounds a half up, where `format` takes the even neighbour.
    if size >= 10. || size.fract() < 0.05 { size.round().to_string() } else { format!("{:.1}", size + 1e-12) }
}

fn unit(bytes: i64) -> (f64, &'static str) {
    const GB: f64 = (1_i64 << 30) as f64;
    // Between the two, whole gigabytes say more.
    if bytes as f64 >= 10_240. * GB { (1024. * GB, "TB") } else { (GB, "GB") }
}

/// `48 GB`.
pub fn amount(bytes: i64) -> String {
    let (unit, name) = unit(bytes);
    format!("{} {name}", size(bytes, unit))
}

/// `61 of 80 GB`.
pub fn used(used: Option<i64>, total: Option<i64>) -> String {
    match (used, total) {
        (Some(used), Some(total)) => {
            let (unit, name) = unit(total);
            format!("{} of {} {name}", size(used, unit), size(total, unit))
        }
        (Some(used), None) => amount(used),
        (None, Some(total)) => amount(total),
        (None, None) => "–".into(),
    }
}

/// `A100-SXM4-80GB`: the maker goes without saying.
pub fn model(gpu: &HostGpuSnapshot) -> &str {
    let name = gpu.name.trim();
    name.strip_prefix("NVIDIA ").unwrap_or(name).trim_start_matches("GeForce ")
}

/// `8 × A100-SXM4-80GB, 2 × RTX 4090`, in the order of the first of each.
pub fn models(gpus: &[HostGpuSnapshot]) -> String {
    let mut counts: Vec<(&str, usize)> = vec![];
    for name in gpus.iter().map(model) {
        match counts.iter_mut().find(|(known, _)| *known == name) {
            Some((_, count)) => *count += 1,
            None => counts.push((name, 1)),
        }
    }
    counts.iter().map(|(name, count)| if *count == 1 { (*name).to_owned() } else { format!("{count} × {name}") }).collect::<Vec<_>>().join(", ")
}

/// `43%` of a fraction, or a dash for what is not known.
pub fn part(fraction: Option<f64>) -> String {
    fraction.map_or("–".into(), |fraction| format!("{}%", (fraction.clamp(0., 1.) * 100.).round()))
}

/// `CPU 23%`, `Memory 41%`, `2 threads running`: a node's figures besides its GPUs.
pub fn figures(load: &NodeLoad) -> Vec<String> {
    let (now, total) = (&load.now, load.now.total_memory_bytes);
    let free = if total == 0 { 0. } else { now.available_memory_bytes as f64 / total as f64 };
    let threads = match load.running_threads {
        0 => "No threads running".into(),
        1 => "1 thread running".into(),
        count => format!("{count} threads running"),
    };
    now.cpu_utilization.as_ref().map(|cpu| format!("CPU {}", part(Some(cpu.0)))).into_iter().chain([format!("Memory {}", part(Some(1. - free))), threads]).collect()
}

/// `2 × RTX A6000 at 40% on average`.
pub fn gpu_figure(load: &NodeLoad) -> String {
    let all = gpus(load);
    let known: Vec<f64> = all.iter().filter_map(|gpu| Some(gpu.utilization.as_ref()?.0)).collect();
    match (all.len(), known.len()) {
        (0, _) => "No GPUs".into(),
        (_, 0) => models(all),
        (count, _) => format!("{} at {}{}", models(all), part(Some(known.iter().sum::<f64>() / known.len() as f64)), if count == 1 { "" } else { " on average" }),
    }
}

/// `45 s ago` or `3 min ago`.
pub fn ago(millis: i64) -> String {
    match millis.max(0) {
        ..EVERY => "now".into(),
        millis @ ..MINUTE => format!("{} s ago", millis / SECOND),
        millis => format!("{} min ago", millis / MINUTE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_000 * MINUTE + 7 * SECOND;

    fn reading(continues: bool, samples: &[(i64, i64)]) -> NodeLoadReading {
        let samples: Vec<Value> = samples.iter().map(|(age, cpu)| json!({ "ageMs": age * SECOND, "cpu": cpu, "memory": 50, "gpus": [[cpu, 10], [null, 20]] })).collect();
        let gpu = |index: i64| json!({ "index": index, "name": "NVIDIA A100", "utilization": 0.5, "usedMemoryBytes": 1, "totalMemoryBytes": 2, "users": [] });
        let now = json!({ "sampledAt": 1, "cpuUtilization": 0.5, "cpuCount": 8, "availableMemoryBytes": 1, "totalMemoryBytes": 2, "gpus": [gpu(0), gpu(1)] });
        let load = json!({ "now": now, "nowAgeMs": 1_000, "runningThreads": 0, "average": { "minutes": 1, "cpu": 1, "memory": 1, "gpus": [1, 1] }, "samples": samples, "continues": continues, "cursor": "c" });
        serde_json::from_value(json!({ "environmentId": "a", "label": "node1", "nodeCount": 1, "result": { "status": "ok", "load": load } })).unwrap()
    }

    fn machine(samples: &[(i64, i64)]) -> Machine {
        let mut machine = Machine::default();
        machine.hear(reading(false, samples), NOW);
        machine
    }

    fn cpu(machine: &Machine, now: i64, range: Range) -> Vec<Option<i64>> {
        machine.graphs(&Window::until(now, range)).cpu.iter().map(|value| value.map(|value| value.round() as i64)).collect()
    }

    #[test]
    fn uneven_samples_make_an_even_line_and_missing_ones_a_gap() {
        // Two fall into one step and none into the next, as polls and samples drift apart.
        let drifting = machine(&[(66, 10), (53, 20), (38, 40), (8, 60)]);
        assert_eq!(cpu(&drifting, NOW, Range::Short)[15..], [Some(15), Some(40), Some(46), Some(60), Some(60)]);
        // A minute between two samples is no line. The last value holds for a moment.
        let away = machine(&[(95, 10), (80, 20), (20, 40)]);
        let steps = cpu(&away, NOW, Range::Short);
        assert_eq!(steps[13..], [Some(10), Some(20), None, None, None, Some(40), Some(40)]);
        let known: Vec<Option<f32>> = steps.iter().map(|step| step.map(|step| step as f32)).collect();
        assert_eq!(lines(&known), [13..15, 18..20]);
    }

    #[test]
    fn a_node_that_stops_answering_leaves_a_gap_at_the_end() {
        let away = machine(&[(15, 10), (0, 20)]);
        assert_eq!(cpu(&away, NOW + 2 * MINUTE, Range::Short)[10..], [Some(10), Some(20), Some(20), Some(20), None, None, None, None, None, None]);
    }

    #[test]
    fn longer_steps_average_their_samples() {
        let steps = cpu(&machine(&[(37, 10), (22, 30), (7, 50)]), NOW, Range::Hour);
        assert_eq!((steps.len(), &steps[118..]), (120, &[Some(20), Some(50)][..]));
    }

    #[test]
    fn an_answer_continues_or_replaces_what_is_held() {
        let mut node = machine(&[(15, 10), (0, 20)]);
        node.hear(reading(true, &[(0, 30)]), NOW + EVERY);
        assert_eq!(cpu(&node, NOW + EVERY, Range::Short)[17..], [Some(10), Some(20), Some(30)]);
        node.hear(reading(false, &[(0, 40)]), NOW + 2 * EVERY);
        assert_eq!(cpu(&node, NOW + 2 * EVERY, Range::Short)[17..], [None, None, Some(40)]);
        node.hear(reading(true, &[(0, 50)]), NOW + 62 * MINUTE);
        assert_eq!(node.samples.len(), 1);
        // A driver that does not tell the load of a GPU still tells its memory.
        let graphs = node.graphs(&Window::until(NOW + 62 * MINUTE, Range::Short));
        assert_eq!((graphs.gpus[1].load.last(), graphs.gpus[1].memory.last()), (Some(&None), Some(&Some(20.))));
    }

    #[test]
    fn figures_read_well() {
        const GB: i64 = 1 << 30;
        assert_eq!(used(Some(61 * GB), Some(80 * GB)), "61 of 80 GB");
        assert_eq!(used(Some(GB * 3 / 2), Some(24 * GB)), "1.5 of 24 GB");
        assert_eq!(used(Some(512 * GB), Some(2048 * GB)), "512 of 2048 GB");
        assert_eq!((percent(Some(99.6)), percent(None)), ("100%".into(), "–".into()));
        assert_eq!(share(Some(1), Some(0)), None);
        let load = reading(false, &[]).result;
        let Outcome::Ok(ok) = load else { unreachable!() };
        assert_eq!(models(gpus(&ok.load)), "2 × A100");
    }

    #[test]
    #[ignore = "generate RS3_NODES_CASES with conformance/nodes.mjs"]
    fn figures_match_web() {
        let cases: Value = serde_json::from_slice(&std::fs::read(std::env::var("RS3_NODES_CASES").unwrap()).unwrap()).unwrap();
        for case in cases["loads"].as_array().unwrap() {
            let mut load = json!({ "nowAgeMs": 1, "average": { "minutes": 1, "cpu": 1, "memory": 1, "gpus": [] }, "samples": [], "continues": false, "cursor": "c" });
            load.as_object_mut().unwrap().extend(case["load"].as_object().unwrap().clone());
            (load["now"]["sampledAt"], load["now"]["cpuCount"]) = (json!(1), json!(8));
            let load: NodeLoad = serde_json::from_value(load).unwrap();
            assert_eq!(json!(figures(&load)), case["figures"], "{case}");
            assert_eq!(json!(models(gpus(&load))), case["models"], "{case}");
            for (gpu, told) in gpus(&load).iter().zip(case["gpus"].as_array().unwrap()) {
                let is_known = gpu.used_memory_bytes.is_some() || gpu.total_memory_bytes.is_some();
                let memory = is_known.then(|| used(gpu.used_memory_bytes, gpu.total_memory_bytes));
                assert_eq!(json!([part(gpu.utilization.as_ref().map(|busy| busy.0)), memory]), *told, "{case}");
            }
        }
    }
}
