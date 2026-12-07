mod graph;
mod ffmpeg;
mod dsl;
mod compiler;
use graph::{
    FrameBuffer, FrameCtx, Node,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A half-open timeline span [start_frame, end_frame) with a stable active-node set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeSegment {
    pub start_frame: u32,
    pub end_frame: u32,
    pub active_nodes: Vec<String>,
}

/// Partition [0, frame_count) wherever any node enters or leaves its active range.
/// Node ranges in the graph are inclusive; returned segments are half-open.
pub fn schedule_segments(graph: &HashMap<String, Node>, frame_count: u32) -> Vec<TimeSegment> {
    if frame_count == 0 { return Vec::new(); }
    let mut boundaries = vec![0, frame_count];
    for node in graph.values() {
        if node.start_frame < frame_count { boundaries.push(node.start_frame); }
        let after_end = node.end_frame.saturating_add(1);
        if after_end < frame_count { boundaries.push(after_end); }
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    boundaries.windows(2).filter_map(|w| {
        let start = w[0]; let end = w[1];
        if start >= end { return None; }
        let mut active_nodes: Vec<String> = graph.iter()
            .filter(|(_, n)| n.start_frame <= start && start <= n.end_frame)
            .map(|(name, _)| name.clone()).collect();
        active_nodes.sort();
        Some(TimeSegment { start_frame: start, end_frame: end, active_nodes })
    }).collect()
}

fn scheduled_filtergraph(segments: &[TimeSegment], fps: f64, blur_radius: u32) -> String {
    let enabled = |node_name: &str| {
        segments.iter()
            .filter(|segment| segment.active_nodes.iter().any(|name| name == node_name))
            .map(|segment| {
                let start = segment.start_frame as f64 / fps;
                let end = segment.end_frame.saturating_sub(1) as f64 / fps;
                format!("between(t,{start:.6},{end:.6})")
            })
            .collect::<Vec<_>>()
            .join("+")
    };
    let grayscale = enabled("grayscale");
    let blur = enabled("blur");
    let mut filters = Vec::new();
    if !grayscale.is_empty() {
        filters.push(format!("eq=saturation=0:enable='{grayscale}'"));
    }
    if !blur.is_empty() {
        filters.push(format!("boxblur={blur_radius}:1:enable='{blur}'"));
    }
    filters.join(",")
}

/// Evaluate one frame. Returns `None` if `root` is inactive (or produces nothing) at `frame_idx`.
pub fn evaluate_frame(
    graph: &HashMap<String, Node>,
    frame_idx: u32,
    root: &str,
) -> Option<FrameBuffer> {
    let mut cache: HashMap<String, Option<FrameBuffer>> = HashMap::new();
    let mut visiting = HashSet::new();
    eval_node(graph, frame_idx, root, &mut cache, &mut visiting)
}

fn eval_node(
    graph: &HashMap<String, Node>,
    frame_idx: u32,
    name: &str,
    cache: &mut HashMap<String, Option<FrameBuffer>>,
    visiting: &mut HashSet<String>,
) -> Option<FrameBuffer> {
    if let Some(buf) = cache.get(name) {
        return buf.clone();
    }
    if !visiting.insert(name.to_string()) {
        panic!("cycle detected at node {name}");
    }

    let node = graph
        .get(name)
        .unwrap_or_else(|| panic!("unknown node '{name}'"));

    // Outside the node's active range: it contributes nothing.
    let output = if frame_idx < node.start_frame || frame_idx > node.end_frame {
        None
    } else {
        let inputs: Vec<Option<FrameBuffer>> = node
            .dependencies
            .iter()
            .map(|dep| eval_node(graph, frame_idx, dep, cache, visiting))
            .collect();

        let ctx = FrameCtx {
            global: frame_idx,
            local: frame_idx - node.start_frame,
        };
        node.processor.process(ctx, &inputs)
    };

    visiting.remove(name);
    cache.insert(name.to_string(), output.clone());
    output
}

fn main() {
    if let Err(err) = run_cli(std::env::args_os().skip(1)) {
        eprintln!("Error: {err}\n\nRun `vfx-dag --help` for usage.");
        std::process::exit(2);
    }
}

fn run_cli(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<(), String> {
    let mut args = args.into_iter();
    let first = args.next().ok_or_else(usage)?;
    if first == "-h" || first == "--help" {
        println!("{}", usage());
        return Ok(());
    }
    let script_path = PathBuf::from(first);
    let duration = match args.next() {
        Some(value) => value
            .to_str()
            .ok_or("Preview duration must be a number")?
            .parse::<u32>()
            .map_err(|_| "Preview duration must be a whole number of seconds")?,
        None => 5,
    };
    if args.next().is_some() {
        return Err("Too many arguments".into());
    }
    if duration == 0 || duration > 15 {
        return Err("Preview duration must be between 1 and 15 seconds".into());
    }

    let script_text = std::fs::read_to_string(&script_path)
        .map_err(|e| format!("Cannot read script '{}': {e}", script_path.display()))?;
    let mut script = dsl::parse_script(&script_text)?;
    let base = script_path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    script.source = resolve_script_path(base, &script.source);
    script.output = resolve_script_path(base, &script.output);

    ffmpeg::render_preview(&script, duration)?;
    println!("Rendered {}", script.output);
    Ok(())
}

fn resolve_script_path(base: &Path, path: &str) -> String {
    let path = Path::new(path);
    if path.is_absolute() { path.to_string_lossy().into_owned() }
    else { base.join(path).to_string_lossy().into_owned() }
}

fn usage() -> String {
    "Usage: vfx-dag <script-file> [preview-seconds]\n\
     Preview length defaults to 5 seconds (allowed: 1-15).\n\
     Example: cargo run -- edit.vfx 5".into()
}

#[cfg(test)]
mod tests {
    use super::{schedule_segments, scheduled_filtergraph, TimeSegment};
    use std::collections::HashMap;

    #[test]
    fn zero_frame_timeline_has_no_segments() {
        assert!(schedule_segments(&HashMap::new(), 0).is_empty());
    }

    #[test]
    fn scheduler_splits_at_overlapping_effect_boundaries() {
        use crate::graph::{BoxBlur, ClipSource, ColorCorrection, GraphBuilder};

        let (graph, _) = GraphBuilder::new()
            .add_clip("source", 0, 99, Box::new(ClipSource { color: [30, 80, 160], width: 1, height: 1 }))
            .add_clip("grayscale", 20, 59, Box::new(ColorCorrection { brightness: 0.0, contrast: 1.0, saturation: 0.0 }))
            .add_clip("blur", 40, 79, Box::new(BoxBlur { radius: 1 }))
            .depends_on("grayscale", "source")
            .depends_on("blur", "grayscale")
            .build();

        let segments = super::schedule_segments(&graph, 100);
        assert_eq!(segments, vec![
            TimeSegment { start_frame: 0, end_frame: 20, active_nodes: vec!["source".into()] },
            TimeSegment { start_frame: 20, end_frame: 40, active_nodes: vec!["grayscale".into(), "source".into()] },
            TimeSegment { start_frame: 40, end_frame: 60, active_nodes: vec!["blur".into(), "grayscale".into(), "source".into()] },
            TimeSegment { start_frame: 60, end_frame: 80, active_nodes: vec!["blur".into(), "source".into()] },
            TimeSegment { start_frame: 80, end_frame: 100, active_nodes: vec!["source".into()] },
        ]);
    }

    #[test]
    fn filtergraph_uses_configured_blur_radius() {
        let segments = vec![TimeSegment {
            start_frame: 0,
            end_frame: 10,
            active_nodes: vec!["blur".into()],
        }];

        assert_eq!(
            scheduled_filtergraph(&segments, 24.0, 100),
            "boxblur=100:1:enable='between(t,0.000000,0.375000)'"
        );
    }
}
