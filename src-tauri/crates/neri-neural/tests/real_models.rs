//! 用真模型核对推理运行库：同一份输入在各个平台上要算出同样的结果
//!
//! 需要运行库和已发布的模型文件，平时跳过；CI 在三个系统上都跑。
//!
//! ```bash
//! node scripts/neural/fetch-models.mjs models
//! NERI_NEURAL_DIR=<运行库目录> NERI_NEURAL_MODELS=models \
//!   cargo test -p neri-neural --test real_models -- --ignored
//! ```

use neri_neural::runtime::Model;
use std::path::PathBuf;

struct Reference {
    file: &'static str,
    /// 输入的幅度，取接近真实频谱的值
    scale: f32,
    /// 输出的均方根
    level: f32,
    /// 输出在五等分点上的值
    samples: [f32; 4],
}

/// macOS arm64 上算出来的值
const REFERENCES: [Reference; 4] = [
    Reference {
        file: "nvs-m-v1.pte",
        scale: 50.0,
        level: 1.285_530_5,
        samples: [-0.509_231_5, 0.238_739_85, -3.027_986_8, 0.401_163_43],
    },
    Reference {
        file: "nvs-p-v5.pte",
        scale: 50.0,
        level: 0.010_966_126,
        samples: [
            -0.000_025_616_6,
            -0.000_027_694_1,
            -0.000_376_331,
            0.000_185_276_2,
        ],
    },
    Reference {
        file: "nla-c-v3.pte",
        scale: 8.0,
        level: 8.337_466,
        samples: [3.419_612, 3.430_136_7, 3.295_99, 3.282_332],
    },
    Reference {
        file: "nla-t-v3.pte",
        scale: 8.0,
        level: 11.919_737,
        samples: [3.389_249_3, 3.400_402_5, 3.278_412_3, 3.331_710_8],
    },
];

/// 相对均方根的容差：不同处理器的内核舍入不同，算错的内核会差出很多
const TOLERANCE: f32 = 0.02;

fn model_path(file: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("NERI_NEURAL_MODELS").expect("NERI_NEURAL_MODELS")).join(file)
}

/// 确定的伪随机输入
fn fill(input: &mut [f32], scale: f32) {
    let mut state = 0x2545_f491_u32;
    for sample in input {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *sample = (state as f32 / u32::MAX as f32 - 0.5) * scale;
    }
}

fn level(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / samples.len() as f64).sqrt()
        as f32
}

fn run(file: &str, scale: f32, threads: usize) -> Vec<f32> {
    let mut model = Model::open(&model_path(file), threads).expect("the model loads");
    fill(model.input(), scale);
    let first = model.run().expect("the model runs").to_vec();
    // 同一个实例接着用：上一次留下的状态不能影响结果
    fill(model.input(), scale);
    let second = model.run().expect("the model runs again");
    assert!(first == second, "{file} is not repeatable");
    first
}

#[test]
#[ignore = "needs NERI_NEURAL_MODELS and the inference runtime"]
fn models_compute_the_same_results_everywhere() {
    for reference in &REFERENCES {
        for threads in [1, 2] {
            let output = run(reference.file, reference.scale, threads);
            let actual = level(&output);
            let samples: Vec<f32> = (1..=4)
                .map(|part| output[output.len() * part / 5])
                .collect();
            println!(
                "{}: {} values, level {actual}, {samples:?}",
                reference.file,
                output.len()
            );
            let allowed = reference.level * TOLERANCE;
            assert!(
                (actual - reference.level).abs() < allowed,
                "{}",
                reference.file
            );
            for (sample, expected) in samples.iter().zip(reference.samples) {
                assert!((sample - expected).abs() < allowed, "{}", reference.file);
            }
        }
    }
}
