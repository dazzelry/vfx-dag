
use crate::compiler::compile_filtergraph;
use crate::dsl::parse_script;
use std::{
    path::Path,
    process::Command,
};

pub fn render_preview(
    script_text: &str,
    duration_seconds: u32,
) -> Result<(), String> {
    let script = parse_script(script_text)?;

    if duration_seconds == 0 || duration_seconds > 15 {
        return Err("Preview duration must be between 1 and 15 seconds".into());
    }

    let input = Path::new(&script.source);
    let output_path = Path::new(&script.output);

    if !input.is_file() {
        return Err(format!(
            "Source video not found: {}",
            input.display()
        ));
    }

    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Cannot create output directory: {e}"))?;
    }

    let dimensions = probe_dimensions(&script.source)?;
    let filtergraph = compile_filtergraph(&script.operations, dimensions);

    // Use FFMPEG_PATH if configured; otherwise search PATH.
    let ffmpeg = std::env::var_os("FFMPEG_PATH")
        .unwrap_or_else(|| "ffmpeg".into());

    let result = Command::new(&ffmpeg)
        .arg("-y")
        .arg("-i")
        .arg(&script.source)
        .arg("-map")
        .arg("0:v:0")
        .arg("-map")
        .arg("0:a?")
        .arg("-t")
        .arg(duration_seconds.to_string())
        .arg("-vf")
        .arg(&filtergraph)
        .arg("-c:v")
        .arg("libx264")
        .arg("-c:a")
        .arg("copy")
        .arg("-preset")
        .arg("medium")
        .arg("-crf")
        .arg("18")
        .arg("-pix_fmt")
        .arg("yuv420p")
        .arg("-movflags")
        .arg("+faststart")
        .arg(output_path)
        .output()
        .map_err(|e| {
            format!(
                "Could not launch FFmpeg. Add it to PATH or set \
                 FFMPEG_PATH to ffmpeg.exe. Details: {e}"
            )
        })?;

    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(format!("FFmpeg render failed:\n{stderr}"));
    }

    Ok(())
}

fn probe_dimensions(input: &str) -> Result<(u32, u32), String> {
    let ffmpeg = std::env::var_os("FFMPEG_PATH").unwrap_or_else(|| "ffmpeg".into());
    let ffmpeg_path = Path::new(&ffmpeg);
    let ffprobe = if ffmpeg_path.components().count() > 1 {
        let mut path = ffmpeg_path.to_path_buf();
        path.set_file_name(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" });
        path.into_os_string()
    } else {
        "ffprobe".into()
    };
    let result = Command::new(ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=s=x:p=0"])
        .arg(input)
        .output()
        .map_err(|e| format!("Could not launch ffprobe to read source dimensions: {e}"))?;
    if !result.status.success() {
        return Err(format!("Could not read source video dimensions:\n{}", String::from_utf8_lossy(&result.stderr)));
    }
    let output = String::from_utf8_lossy(&result.stdout);
    let (width, height) = output.trim().split_once('x')
        .ok_or_else(|| format!("Unexpected ffprobe dimensions output: {}", output.trim()))?;
    let width = width.parse().map_err(|_| "Invalid source video width from ffprobe".to_string())?;
    let height = height.parse().map_err(|_| "Invalid source video height from ffprobe".to_string())?;
    Ok((width, height))
}
