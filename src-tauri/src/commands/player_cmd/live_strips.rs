//! On-demand visualizer snapshots. No timer, raw PCM or Mod access to the microphone.

use super::*;
use neri_playback::live_audio::LiveAudioFrame;

/// A byte per sample; the WebGL side already needs normalized 8-bit textures.
#[derive(Serialize)]
pub struct PackedLiveSound {
    generation: u64,
    bands: Option<Vec<u8>>,
    waveform: Option<Vec<u8>>,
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
        clock.live_audio_snapshot(analyzer.get_or_insert_with(Default::default))
    };
    let generation = {
        let player = state.player.try_lock()?;
        let current_clock = player.live_audio_clock()?;
        if player.transition_generation() != transition || !Arc::ptr_eq(&clock, &current_clock) {
            return None;
        }
        current_clock.live_audio_generation()
    };
    Some(pack_snapshot(generation, frame))
}

fn pack_snapshot(generation: u64, frame: Option<LiveAudioFrame>) -> PackedLiveSound {
    // Include the current output generation even while its PCM window is not
    // ready. A delayed snapshot from the previous output must never enter the
    // new generation's cache.
    let frame = frame.filter(|frame| frame.generation == generation);
    let (bands, waveform) = match frame {
        Some(frame) => (
            Some(frame.spectrum.into_iter().map(unsigned_sample).collect()),
            Some(frame.waveform.into_iter().map(signed_sample).collect()),
        ),
        None => (None, None),
    };
    PackedLiveSound {
        generation,
        bands,
        waveform,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_strips_only_pack_pcm_from_the_current_generation() {
        let frame = LiveAudioFrame {
            generation: 7,
            spectrum: [0.5; neri_playback::live_audio::SPECTRUM_BANDS],
            waveform: [0.0; neri_playback::live_audio::WAVEFORM_POINTS],
        };
        let current = pack_snapshot(7, Some(frame.clone()));
        assert_eq!(current.generation, 7);
        assert_eq!(current.bands.unwrap(), vec![128; 64]);
        assert_eq!(current.waveform.unwrap(), vec![128; 128]);

        let stale = pack_snapshot(8, Some(frame));
        assert_eq!(stale.generation, 8);
        assert!(stale.bands.is_none());
        assert!(stale.waveform.is_none());
        let warming_up = pack_snapshot(9, None);
        assert_eq!(warming_up.generation, 9);
        assert!(warming_up.bands.is_none());
        assert!(warming_up.waveform.is_none());
    }

    #[test]
    fn packs_silent_spectrum_and_signed_waveform_for_unorm_textures() {
        assert_eq!([0.0, 0.5, 1.0].map(unsigned_sample), [0, 128, 255]);
        assert_eq!([-1.0, 0.0, 1.0].map(signed_sample), [0, 128, 255]);
        assert_eq!([-2.0, 2.0].map(signed_sample), [0, 255]);
    }
}
