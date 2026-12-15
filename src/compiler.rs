use crate::dsl::Operation;

pub fn compile_filtergraph(
    operations: &[Operation],
    dimensions: (u32, u32),
) -> String {
    let (width, height) = dimensions;
    let mut filters = Vec::new();

    for operation in operations {
        match operation {
            Operation::Scale { width, height } => {
                filters.push(format!("scale={width}:{height}"));
            }

            Operation::ScaleSource => {
                filters.push(format!("scale={width}:{height}"));
            }

            Operation::HorizontalFlip => {
                filters.push("hflip".to_string());
            }

            Operation::Blur { radius } if *radius > 0 => {
                filters.push(format!("boxblur={radius}:1"));
            }

            Operation::Blur { .. } => {}

            Operation::Color {
                contrast,
                saturation,
            } => {
                filters.push(format!(
                    "eq=contrast={contrast}:saturation={saturation}"
                ));
            }

            Operation::Opacity { keyframes } => {
                let mut expression = format!("{:.6}", keyframes[0].1);
                for pair in keyframes.windows(2) {
                    let (start_frame, start_value) = pair[0];
                    let (end_frame, end_value) = pair[1];
                    let slope = (end_value - start_value) / (end_frame - start_frame) as f32;
                    expression = format!(
                        "if(lt(n,{end_frame}),{start_value:.6}+({slope:.9})*(n-{start_frame}),{expression})"
                    );
                }
                let (last_frame, last_value) = *keyframes.last().expect("validated opacity keyframes");
                expression = format!("if(lt(n,{last_frame}),{expression},{last_value:.6})");
                filters.push(format!("colorchannelmixer=aa='{expression}'"));
            }
        }
    }

    if filters.is_empty() {
        "null".to_string()
    } else {
        filters.join(",")
    }
}
