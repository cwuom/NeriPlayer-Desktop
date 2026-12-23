// Rust 与移动端 C++ 之间的 C 接口，对应 Android 上的两份 JNI 文件。
// 传进来的长度由 Rust 一侧保证；这里不抛异常，内存不足按失败返回
#include "lyricalign/neri_lyricalign_pron.h"
#include "lyricalign/neri_lyricalign_session.h"
#include "lyricalign/neri_lyricalign_song.h"
#include "vocalsep/neri_vocalsep_stft.h"

#include <algorithm>
#include <climits>
#include <cstddef>
#include <cstdint>
#include <new>
#include <string_view>
#include <vector>

namespace {

using neri::lyricalign::FrameScores;
using neri::lyricalign::Language;
using neri::lyricalign::Lyrics;
using neri::lyricalign::PronunciationTable;
using neri::lyricalign::SongSession;
using neri::vocalsep::StftLayout;
using neri::vocalsep::WindowCodec;

// 与 src/align/native.rs 的同名常量一致
constexpr int32_t kNoOffset = INT_MIN;
constexpr int32_t kFailed = INT_MAX;

template <typename Body, typename Fallback>
auto guarded(Fallback fallback, Body&& body) noexcept -> Fallback {
    try {
        return body();
    } catch (...) {
        return fallback;
    }
}

}  // namespace

extern "C" {

WindowCodec* neri_vocal_codec_create(int32_t fft_size, int32_t hop, int32_t bins, int32_t frames) {
    return guarded(static_cast<WindowCodec*>(nullptr), [&]() -> WindowCodec* {
        StftLayout layout;
        layout.fftSize = fft_size;
        layout.hop = hop;
        layout.bins = bins;
        layout.frames = frames;
        auto* codec = new WindowCodec(layout);
        if (codec->valid()) return codec;
        delete codec;
        return nullptr;
    });
}

void neri_vocal_codec_destroy(WindowCodec* codec) { delete codec; }

int32_t neri_vocal_codec_window_frames(const WindowCodec* codec) { return codec->windowFrames(); }

size_t neri_vocal_codec_spectrum_len(const WindowCodec* codec) { return codec->spectrumSize(); }

void neri_vocal_codec_analyze(WindowCodec* codec, const float* stereo, float gain, float* spectrum) {
    codec->analyze(stereo, gain, spectrum);
}

void neri_vocal_codec_synthesize(WindowCodec* codec, const float* spectrum, float scale, float* stereo) {
    codec->synthesize(spectrum, scale, stereo);
}

// data 在对象销毁之前必须一直有效
PronunciationTable* neri_pronunciation_open(const uint8_t* data, size_t size) {
    return guarded(static_cast<PronunciationTable*>(nullptr), [&]() -> PronunciationTable* {
        auto* table = new PronunciationTable(data, size);
        if (table->valid()) return table;
        delete table;
        return nullptr;
    });
}

void neri_pronunciation_close(PronunciationTable* table) { delete table; }

// 逐字写「符号个数, 符号…」。返回需要的长度，超过 capacity 时没有写完；失败返回负数
int64_t neri_pronunciation_read(
    const PronunciationTable* table, const char16_t* text, size_t text_len, const int32_t* unit_ends, size_t units,
    int32_t language, int32_t* out, size_t capacity) {
    return guarded(int64_t{-1}, [&]() -> int64_t {
        const std::vector<int> ends(unit_ends, unit_ends + units);
        size_t written = 0;
        const auto put = [&](int value) {
            if (written < capacity) out[written] = value;
            ++written;
        };
        for (const auto& unit : table->read(std::u16string_view(text, text_len), ends, static_cast<Language>(language))) {
            put(static_cast<int>(unit.size()));
            for (const int symbol : unit) put(symbol);
        }
        return static_cast<int64_t>(written);
    });
}

SongSession* neri_song_create(int32_t sample_rate) {
    return guarded(static_cast<SongSession*>(nullptr), [&]() -> SongSession* {
        auto* song = new SongSession(sample_rate);
        if (song->valid()) return song;
        delete song;
        return nullptr;
    });
}

void neri_song_destroy(SongSession* song) { delete song; }

int32_t neri_song_push(SongSession* song, const float* mono, size_t count) {
    return guarded(0, [&]() -> int {
        song->push(mono, static_cast<int>(count));
        return 1;
    });
}

int32_t neri_song_finish_audio(SongSession* song, int32_t listeners) {
    return guarded(0, [&]() -> int { return song->finishAudio(listeners); });
}

// out 至少 kMelBands * kWindowMelFrames 个数
int32_t neri_song_read_window(const SongSession* song, int32_t index, float* out) {
    return guarded(0, [&]() -> int { return song->readWindow(index, out) ? 1 : 0; });
}

// values 至少 kWindowScoreFrames * (symbols + voiced) 个数
int32_t neri_song_store_scores(
    SongSession* song, int32_t listener, int32_t index, const float* values, int32_t symbols, int32_t voiced) {
    return guarded(0, [&]() -> int { return song->storeScores(listener, index, values, symbols, voiced != 0) ? 1 : 0; });
}

// starts、ends 各 units 个，confidence、trusted 各 lines 个。
// 返回歌词自带时间的整体偏移；看不出规律时返回 kNoOffset，无法对齐时返回 kFailed
int32_t neri_song_align(
    const SongSession* song, const int32_t* symbols, size_t symbol_count, const int32_t* unit_ends, size_t units,
    const int32_t* line_ends, size_t lines, const uint8_t* asides, const int32_t* line_starts, size_t line_start_count,
    int32_t* starts, int32_t* ends, float* confidence, uint8_t* trusted) {
    return guarded(kFailed, [&]() -> int32_t {
        if (!song->ready()) return kFailed;
        const FrameScores scores = song->scores(0);
        const Lyrics lyrics{
            std::vector<int>(symbols, symbols + symbol_count),
            std::vector<int>(unit_ends, unit_ends + units),
            std::vector<int>(line_ends, line_ends + lines),
            std::vector<uint8_t>(asides, asides + units),
        };
        if (!lyrics.valid(scores.symbols)) return kFailed;
        const std::vector<int> hints(line_starts, line_starts + line_start_count);
        const auto timing = song->listeners() > 1
            ? neri::lyricalign::timeSongTwice(scores, song->scores(1), lyrics, hints)
            : neri::lyricalign::timeSong(scores, lyrics, hints);
        std::copy(timing.startMs.begin(), timing.startMs.end(), starts);
        std::copy(timing.endMs.begin(), timing.endMs.end(), ends);
        std::copy(timing.confidence.begin(), timing.confidence.end(), confidence);
        std::copy(timing.trusted.begin(), timing.trusted.end(), trusted);
        return timing.offsetMs.value_or(kNoOffset);
    });
}

}  // extern "C"
