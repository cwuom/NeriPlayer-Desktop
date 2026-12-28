//! On-demand visualizer snapshots. No timer, raw PCM or Mod access to the microphone.

use super::*;

/// A byte per sample; the WebGL side already needs normalized 8-bit textures.
#[derive(Serialize)]
pub struct PackedLiveSound {
    bands: Vec<u8>,
    waveform: Vec<u8>,
}

fn unsigned_sample(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn signed_sample(value: f32) -> u8 {
    unsigned_sample(value * 0.5 + 0.5)
}

#[tauri::command]
pub async fn get_live_sound_strips(
    state: State<'_, AppState>,
) -> AppResult<Option<PackedLiveSound>> {
    Ok(snapshot(&state))
}

fn snapshot(state: &AppState) -> Option<PackedLiveSound> {
    let (clock, transition) = {
        let player = state.player.try_lock()?;
        (player.live_audio_clock()?, player.transition_generation())
    };
    // At most one FFT in flight, outside the engine and output callback locks.
    let frame = {
        let mut analyzer = state.live_analyzer.try_lock()?;
        clock.live_audio_snapshot(analyzer.get_or_insert_with(Default::default))?
    };
    {
        let player = state.player.try_lock()?;
        if player.transition_generation() != transition
            || !Arc::ptr_eq(&clock, &player.live_audio_clock()?)
        {
            return None;
        }
    }
    Some(PackedLiveSound {
        bands: frame.spectrum.into_iter().map(unsigned_sample).collect(),
        waveform: frame.waveform.into_iter().map(signed_sample).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_silent_spectrum_and_signed_waveform_for_unorm_textures() {
        assert_eq!([0.0, 0.5, 1.0].map(unsigned_sample), [0, 128, 255]);
        assert_eq!([-1.0, 0.0, 1.0].map(signed_sample), [0, 128, 255]);
        assert_eq!([-2.0, 2.0].map(signed_sample), [0, 255]);
    }
}
