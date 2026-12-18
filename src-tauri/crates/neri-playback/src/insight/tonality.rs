//! 和声线索（对齐 Android `Tonality`）：先用整首歌定调音偏移，再把 36 档细分音级折叠成 12 个半音，
//! 避免现场或升调录音落在两个半音之间

use super::features::{TrackFeatures, FINE_CHROMA};

const CLASSES: usize = 12;

/// 大三和弦比小三和弦多得到的支持，按每格音级总能量归一后取平均。
///
/// 在所有根音上比较两种三和弦，正值偏大调、负值偏小调；没有音高的格不计入，弱线索保留在零附近
pub(super) fn triad_balance(features: &TrackFeatures, cells: &[usize]) -> f32 {
    if cells.is_empty() {
        return 0.0;
    }
    let offset = tuning_offset(&features.fine_chroma);
    let mut pitches = [0.0f32; CLASSES];
    let mut sum = 0.0f64;
    for &cell in cells {
        fold(&features.fine_chroma, cell, offset, &mut pitches);
        let energy: f32 = pitches.iter().sum();
        if energy <= 0.0 {
            continue;
        }
        let (mut major, mut minor) = (0.0f32, 0.0f32);
        for root in 0..CLASSES {
            let fifth = pitches[root] + pitches[(root + 7) % CLASSES];
            major = major.max(fifth + pitches[(root + 4) % CLASSES]);
            minor = minor.max(fifth + pitches[(root + 3) % CLASSES]);
        }
        sum += f64::from((major - minor) / energy);
    }
    (sum / cells.len() as f64) as f32
}

/// 三档细分里整首歌能量最多的那一档就是半音的中心
fn tuning_offset(fine: &[f32]) -> usize {
    let mut per_offset = [0.0f64; 3];
    for (index, value) in fine.iter().enumerate() {
        per_offset[index % 3] += f64::from(*value);
    }
    let mut best = 0;
    for offset in 1..3 {
        if per_offset[offset] > per_offset[best] {
            best = offset;
        }
    }
    best
}

/// 每个半音取中心一档，再加上左右相邻两档的一半
fn fold(fine: &[f32], cell: usize, offset: usize, pitches: &mut [f32; CLASSES]) {
    let base = cell * FINE_CHROMA;
    for (pitch, slot) in pitches.iter_mut().enumerate() {
        let center = pitch * 3 + offset;
        *slot = fine[base + center]
            + 0.5 * fine[base + (center + 1) % FINE_CHROMA]
            + 0.5 * fine[base + (center + FINE_CHROMA - 1) % FINE_CHROMA];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triad_support_is_neutral_without_notes_and_changes_sign_with_the_third() {
        let mut features = TrackFeatures {
            fine_chroma: vec![0.0; FINE_CHROMA],
            ..Default::default()
        };
        assert_eq!(triad_balance(&features, &[]), 0.0);
        assert_eq!(triad_balance(&features, &[0]), 0.0);
        for pitch in [0, 4, 7] {
            features.fine_chroma[pitch * 3] = 1.0;
        }
        assert!(triad_balance(&features, &[0]) > 0.0);
        features.fine_chroma[4 * 3] = 0.0;
        features.fine_chroma[3 * 3] = 1.0;
        assert!(triad_balance(&features, &[0]) < 0.0);
    }

    #[test]
    fn a_detuned_recording_still_folds_onto_whole_semitones() {
        // 整首歌都落在每个半音的第二档，折叠时整体挪一档
        let mut fine = vec![0.0; FINE_CHROMA];
        for pitch in [0, 4, 7] {
            fine[pitch * 3 + 1] = 1.0;
        }
        assert_eq!(tuning_offset(&fine), 1);
        let mut pitches = [0.0; CLASSES];
        fold(&fine, 0, 1, &mut pitches);
        assert_eq!(pitches[0], 1.0);
        assert_eq!(pitches[4], 1.0);
        assert_eq!(pitches[7], 1.0);
        assert_eq!(pitches[3], 0.0);
    }
}
