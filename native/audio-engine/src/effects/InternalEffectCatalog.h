// Generated from the riffra-core internal effect catalog.
#pragma once

#include <array>
#include <cstddef>
#include <span>
#include <string_view>

namespace riffra::effects {

// The tables below wrap at their own width so that regenerating them never
// depends on the formatter version.
// clang-format off

/// Family of one internal effect.
enum class InternalEffectKind {
    eq,
    compressor,
    gate,
    limiter,
    utility,
    transient_shaper,
    filter,
    delay,
    phaser,
    flanger,
    tremolo,
    clipper,
    saturator,
    bitcrusher,
    reverb,
    chorus,
};

/// Mode of a mode-carrying family; `none` for a family without modes.
enum class InternalEffectMode { none, clean, character, tape, drive, wavefold, plate, room, ambient };

/// Catalog identity of one internal effect. A mode selects a catalog whose
/// parameters differ from its siblings.
struct InternalEffectType final {
    InternalEffectKind kind = InternalEffectKind::eq;
    InternalEffectMode mode = InternalEffectMode::none;
    bool operator==(const InternalEffectType&) const = default;
};

/// Physical unit of one parameter.
enum class ParameterUnit { hz, db, ms, percent, ratio, q, discrete, boolean, degrees, bits };

/// Mapping between a physical value and the 0..=1 automation value.
enum class ParameterCurve { linear, log2, discrete };

/// Contract of one catalog parameter. `defaultValue` is the execution projection
/// value: physical for numbers, 0 or 1 for booleans, and the label index for
/// discrete parameters. Labels are the display contract of riffra-core and are
/// not carried into the engine. `choiceValues` is the physical value of every
/// label in the same order, empty when the labels carry no numeric meaning.
struct InternalParameterSpec final {
    std::string_view id;
    std::string_view name;
    ParameterUnit unit = ParameterUnit::discrete;
    double minimum = 0.0;
    double maximum = 0.0;
    double defaultValue = 0.0;
    ParameterCurve curve = ParameterCurve::linear;
    std::size_t choiceCount = 0;
    std::span<const double> choiceValues{};
    bool automatable = false;
};

/// EQ HPF Slope in label order.
inline constexpr std::array<double, 2> eqHpfSlopeChoiceValues {{12.0, 24.0}};
/// EQ LPF Slope in label order.
inline constexpr std::array<double, 2> eqLpfSlopeChoiceValues {{12.0, 24.0}};
/// EQ parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 32> eqParameters {{
    {"hpf_enabled", "HPF Enabled", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, {}, false},
    {"hpf_hz", "HPF Frequency", ParameterUnit::hz, 20.0, 1000.0, 80.0, ParameterCurve::log2, 0, {}, true},
    {"hpf_slope", "HPF Slope", ParameterUnit::discrete, 0.0, 1.0, 1.0, ParameterCurve::discrete, 2, eqHpfSlopeChoiceValues, false},
    {"lpf_enabled", "LPF Enabled", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, {}, false},
    {"lpf_hz", "LPF Frequency", ParameterUnit::hz, 1000.0, 20000.0, 18000.0, ParameterCurve::log2, 0, {}, true},
    {"lpf_slope", "LPF Slope", ParameterUnit::discrete, 0.0, 1.0, 1.0, ParameterCurve::discrete, 2, eqLpfSlopeChoiceValues, false},
    {"band1_enabled", "Band 1 Enabled", ParameterUnit::boolean, 0.0, 1.0, 1.0, ParameterCurve::discrete, 0, {}, true},
    {"band1_type", "Band 1 Type", ParameterUnit::discrete, 0.0, 2.0, 1.0, ParameterCurve::discrete, 3, {}, false},
    {"band1_hz", "Band 1 Frequency", ParameterUnit::hz, 20.0, 20000.0, 100.0, ParameterCurve::log2, 0, {}, true},
    {"band1_gain_db", "Band 1 Gain", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"band1_q", "Band 1 Q", ParameterUnit::q, 0.2, 16.0, 0.71, ParameterCurve::log2, 0, {}, true},
    {"band2_enabled", "Band 2 Enabled", ParameterUnit::boolean, 0.0, 1.0, 1.0, ParameterCurve::discrete, 0, {}, true},
    {"band2_type", "Band 2 Type", ParameterUnit::discrete, 0.0, 2.0, 0.0, ParameterCurve::discrete, 3, {}, false},
    {"band2_hz", "Band 2 Frequency", ParameterUnit::hz, 20.0, 20000.0, 300.0, ParameterCurve::log2, 0, {}, true},
    {"band2_gain_db", "Band 2 Gain", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"band2_q", "Band 2 Q", ParameterUnit::q, 0.2, 16.0, 1.0, ParameterCurve::log2, 0, {}, true},
    {"band3_enabled", "Band 3 Enabled", ParameterUnit::boolean, 0.0, 1.0, 1.0, ParameterCurve::discrete, 0, {}, true},
    {"band3_type", "Band 3 Type", ParameterUnit::discrete, 0.0, 2.0, 0.0, ParameterCurve::discrete, 3, {}, false},
    {"band3_hz", "Band 3 Frequency", ParameterUnit::hz, 20.0, 20000.0, 1000.0, ParameterCurve::log2, 0, {}, true},
    {"band3_gain_db", "Band 3 Gain", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"band3_q", "Band 3 Q", ParameterUnit::q, 0.2, 16.0, 1.0, ParameterCurve::log2, 0, {}, true},
    {"band4_enabled", "Band 4 Enabled", ParameterUnit::boolean, 0.0, 1.0, 1.0, ParameterCurve::discrete, 0, {}, true},
    {"band4_type", "Band 4 Type", ParameterUnit::discrete, 0.0, 2.0, 0.0, ParameterCurve::discrete, 3, {}, false},
    {"band4_hz", "Band 4 Frequency", ParameterUnit::hz, 20.0, 20000.0, 3500.0, ParameterCurve::log2, 0, {}, true},
    {"band4_gain_db", "Band 4 Gain", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"band4_q", "Band 4 Q", ParameterUnit::q, 0.2, 16.0, 1.0, ParameterCurve::log2, 0, {}, true},
    {"band5_enabled", "Band 5 Enabled", ParameterUnit::boolean, 0.0, 1.0, 1.0, ParameterCurve::discrete, 0, {}, true},
    {"band5_type", "Band 5 Type", ParameterUnit::discrete, 0.0, 2.0, 2.0, ParameterCurve::discrete, 3, {}, false},
    {"band5_hz", "Band 5 Frequency", ParameterUnit::hz, 20.0, 20000.0, 10000.0, ParameterCurve::log2, 0, {}, true},
    {"band5_gain_db", "Band 5 Gain", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"band5_q", "Band 5 Q", ParameterUnit::q, 0.2, 16.0, 0.71, ParameterCurve::log2, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Compressor parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 12> compressorCleanParameters {{
    {"detector", "Detector", ParameterUnit::discrete, 0.0, 1.0, 0.0, ParameterCurve::discrete, 2, {}, false},
    {"threshold_db", "Threshold", ParameterUnit::db, -60.0, 0.0, -18.0, ParameterCurve::linear, 0, {}, true},
    {"ratio", "Ratio", ParameterUnit::ratio, 1.0, 20.0, 2.0, ParameterCurve::log2, 0, {}, true},
    {"attack_ms", "Attack", ParameterUnit::ms, 0.1, 200.0, 10.0, ParameterCurve::log2, 0, {}, true},
    {"release_ms", "Release", ParameterUnit::ms, 5.0, 2000.0, 100.0, ParameterCurve::log2, 0, {}, true},
    {"knee_db", "Knee", ParameterUnit::db, 0.0, 24.0, 6.0, ParameterCurve::linear, 0, {}, true},
    {"sc_mode", "Sidechain Filter", ParameterUnit::discrete, 0.0, 1.0, 0.0, ParameterCurve::discrete, 2, {}, false},
    {"sc_freq_hz", "Sidechain Frequency", ParameterUnit::hz, 20.0, 16000.0, 20.0, ParameterCurve::log2, 0, {}, true},
    {"sc_q", "Sidechain Q", ParameterUnit::q, 0.2, 16.0, 0.7071067811865476, ParameterCurve::log2, 0, {}, true},
    {"makeup_db", "Makeup", ParameterUnit::db, -12.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 100.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Compressor parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 6> compressorCharacterParameters {{
    {"pressure", "Pressure", ParameterUnit::percent, 0.0, 100.0, 35.0, ParameterCurve::linear, 0, {}, true},
    {"speed", "Speed", ParameterUnit::percent, 0.0, 100.0, 25.0, ParameterCurve::linear, 0, {}, true},
    {"hold", "Hold", ParameterUnit::percent, 0.0, 100.0, 100.0, ParameterCurve::linear, 0, {}, true},
    {"punch", "Punch", ParameterUnit::percent, -100.0, 100.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 100.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Gate parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 11> gateParameters {{
    {"threshold_db", "Threshold", ParameterUnit::db, -80.0, 0.0, -40.0, ParameterCurve::linear, 0, {}, true},
    {"hysteresis_db", "Hysteresis", ParameterUnit::db, 0.0, 24.0, 6.0, ParameterCurve::linear, 0, {}, true},
    {"range_db", "Range", ParameterUnit::db, 0.0, 80.0, 80.0, ParameterCurve::linear, 0, {}, true},
    {"ratio", "Ratio", ParameterUnit::ratio, 1.0, 20.0, 10.0, ParameterCurve::log2, 0, {}, true},
    {"attack_ms", "Attack", ParameterUnit::ms, 0.05, 100.0, 1.0, ParameterCurve::log2, 0, {}, true},
    {"hold_ms", "Hold", ParameterUnit::ms, 0.0, 500.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"release_ms", "Release", ParameterUnit::ms, 5.0, 4000.0, 150.0, ParameterCurve::log2, 0, {}, true},
    {"sc_mode", "Sidechain Filter", ParameterUnit::discrete, 0.0, 1.0, 0.0, ParameterCurve::discrete, 2, {}, false},
    {"sc_freq_hz", "Sidechain Frequency", ParameterUnit::hz, 20.0, 16000.0, 20.0, ParameterCurve::log2, 0, {}, true},
    {"sc_q", "Sidechain Q", ParameterUnit::q, 0.2, 16.0, 0.7071067811865476, ParameterCurve::log2, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Limiter parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 3> limiterParameters {{
    {"boost_db", "Boost", ParameterUnit::db, 0.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"ceiling_db", "Ceiling", ParameterUnit::db, -12.0, 0.0, -1.0, ParameterCurve::linear, 0, {}, true},
    {"release_ms", "Release", ParameterUnit::ms, 10.0, 1000.0, 100.0, ParameterCurve::log2, 0, {}, true},
}};

/// Utility parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 7> utilityParameters {{
    {"input_db", "Input", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"width", "Width", ParameterUnit::percent, 0.0, 200.0, 100.0, ParameterCurve::linear, 0, {}, true},
    {"mono_bass_enabled", "Mono Bass", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, {}, false},
    {"mono_below_hz", "Mono Below", ParameterUnit::hz, 20.0, 500.0, 120.0, ParameterCurve::log2, 0, {}, true},
    {"invert_left", "Invert Left", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, {}, false},
    {"invert_right", "Invert Right", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, {}, false},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Transient Shaper parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 6> transientShaperParameters {{
    {"attack", "Attack", ParameterUnit::percent, -100.0, 100.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"sustain", "Sustain", ParameterUnit::percent, -100.0, 100.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"attack_speed_ms", "Attack Speed", ParameterUnit::ms, 5.0, 50.0, 15.0, ParameterCurve::log2, 0, {}, true},
    {"sustain_release_ms", "Sustain Release", ParameterUnit::ms, 80.0, 1000.0, 350.0, ParameterCurve::log2, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 100.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Filter Slope in label order.
inline constexpr std::array<double, 2> filterSlopeChoiceValues {{12.0, 24.0}};
/// Filter parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 7> filterParameters {{
    {"filter_type", "Type", ParameterUnit::discrete, 0.0, 2.0, 0.0, ParameterCurve::discrete, 3, {}, false},
    {"slope", "Slope", ParameterUnit::discrete, 0.0, 1.0, 1.0, ParameterCurve::discrete, 2, filterSlopeChoiceValues, false},
    {"cutoff_hz", "Cutoff", ParameterUnit::hz, 20.0, 20000.0, 1000.0, ParameterCurve::log2, 0, {}, true},
    {"resonance", "Resonance", ParameterUnit::percent, 0.0, 100.0, 15.0, ParameterCurve::linear, 0, {}, true},
    {"drive_db", "Drive", ParameterUnit::db, 0.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 100.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Delay Note Division in label order.
inline constexpr std::array<double, 14> delayNoteDivisionChoiceValues {{4.0, 3.0, 2.0, 1.3333333333333333, 1.5, 1.0, 0.6666666666666666, 0.75, 0.5, 0.3333333333333333, 0.375, 0.25, 0.16666666666666666, 0.125}};
/// Delay parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 11> delayParameters {{
    {"routing", "Routing", ParameterUnit::discrete, 0.0, 1.0, 0.0, ParameterCurve::discrete, 2, {}, false},
    {"sync", "Sync", ParameterUnit::boolean, 0.0, 1.0, 1.0, ParameterCurve::discrete, 0, {}, false},
    {"note_division", "Note Division", ParameterUnit::discrete, 0.0, 13.0, 8.0, ParameterCurve::discrete, 14, delayNoteDivisionChoiceValues, false},
    {"time_ms", "Time", ParameterUnit::ms, 1.0, 2000.0, 250.0, ParameterCurve::log2, 0, {}, true},
    {"stereo_offset_ms", "Stereo Offset", ParameterUnit::ms, -50.0, 50.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"feedback", "Feedback", ParameterUnit::percent, 0.0, 95.0, 35.0, ParameterCurve::linear, 0, {}, true},
    {"hp_hz", "Loop HPF", ParameterUnit::hz, 20.0, 2000.0, 120.0, ParameterCurve::log2, 0, {}, true},
    {"lp_hz", "Loop LPF", ParameterUnit::hz, 500.0, 20000.0, 6000.0, ParameterCurve::log2, 0, {}, true},
    {"ducking", "Ducking", ParameterUnit::percent, 0.0, 100.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 30.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Phaser Stages in label order.
inline constexpr std::array<double, 5> phaserStagesChoiceValues {{2.0, 4.0, 6.0, 8.0, 12.0}};
/// Phaser Note Division in label order.
inline constexpr std::array<double, 12> phaserNoteDivisionChoiceValues {{16.0, 8.0, 4.0, 3.0, 2.0, 1.3333333333333333, 1.5, 1.0, 0.6666666666666666, 0.75, 0.5, 0.25}};
/// Phaser parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 10> phaserParameters {{
    {"stages", "Stages", ParameterUnit::discrete, 0.0, 4.0, 2.0, ParameterCurve::discrete, 5, phaserStagesChoiceValues, false},
    {"sync", "Sync", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, {}, false},
    {"rate_hz", "Rate", ParameterUnit::hz, 0.05, 10.0, 0.4, ParameterCurve::log2, 0, {}, true},
    {"note_division", "Note Division", ParameterUnit::discrete, 0.0, 11.0, 2.0, ParameterCurve::discrete, 12, phaserNoteDivisionChoiceValues, false},
    {"depth", "Depth", ParameterUnit::percent, 0.0, 100.0, 65.0, ParameterCurve::linear, 0, {}, true},
    {"center_hz", "Center", ParameterUnit::hz, 100.0, 6000.0, 800.0, ParameterCurve::log2, 0, {}, true},
    {"feedback", "Feedback", ParameterUnit::percent, -90.0, 90.0, 35.0, ParameterCurve::linear, 0, {}, true},
    {"stereo_phase_deg", "Stereo Phase", ParameterUnit::degrees, 0.0, 180.0, 90.0, ParameterCurve::linear, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Flanger Note Division in label order.
inline constexpr std::array<double, 12> flangerNoteDivisionChoiceValues {{16.0, 8.0, 4.0, 3.0, 2.0, 1.3333333333333333, 1.5, 1.0, 0.6666666666666666, 0.75, 0.5, 0.25}};
/// Flanger parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 9> flangerParameters {{
    {"sync", "Sync", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, {}, false},
    {"rate_hz", "Rate", ParameterUnit::hz, 0.05, 10.0, 0.3, ParameterCurve::log2, 0, {}, true},
    {"note_division", "Note Division", ParameterUnit::discrete, 0.0, 11.0, 1.0, ParameterCurve::discrete, 12, flangerNoteDivisionChoiceValues, false},
    {"delay_ms", "Delay", ParameterUnit::ms, 0.3, 15.0, 2.5, ParameterCurve::log2, 0, {}, true},
    {"depth", "Depth", ParameterUnit::percent, 0.0, 100.0, 60.0, ParameterCurve::linear, 0, {}, true},
    {"feedback", "Feedback", ParameterUnit::percent, -90.0, 90.0, 40.0, ParameterCurve::linear, 0, {}, true},
    {"stereo_phase_deg", "Stereo Phase", ParameterUnit::degrees, 0.0, 180.0, 90.0, ParameterCurve::linear, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Tremolo Note Division in label order.
inline constexpr std::array<double, 12> tremoloNoteDivisionChoiceValues {{16.0, 8.0, 4.0, 3.0, 2.0, 1.3333333333333333, 1.5, 1.0, 0.6666666666666666, 0.75, 0.5, 0.25}};
/// Tremolo parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 6> tremoloParameters {{
    {"sync", "Sync", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, {}, false},
    {"rate_hz", "Rate", ParameterUnit::hz, 0.05, 20.0, 4.0, ParameterCurve::log2, 0, {}, true},
    {"note_division", "Note Division", ParameterUnit::discrete, 0.0, 11.0, 10.0, ParameterCurve::discrete, 12, tremoloNoteDivisionChoiceValues, false},
    {"depth", "Depth", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"stereo_phase_deg", "Stereo Phase", ParameterUnit::degrees, 0.0, 180.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Clipper Stages in label order.
inline constexpr std::array<double, 6> clipperStagesChoiceValues {{1.0, 2.0, 3.0, 4.0, 5.0, 6.0}};
/// Clipper parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 6> clipperParameters {{
    {"boost_db", "Boost", ParameterUnit::db, 0.0, 18.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"ceiling_db", "Ceiling", ParameterUnit::db, -12.0, 0.0, -0.5, ParameterCurve::linear, 0, {}, true},
    {"output_mode", "Output Mode", ParameterUnit::discrete, 0.0, 2.0, 0.0, ParameterCurve::discrete, 3, {}, false},
    {"stages", "Stages", ParameterUnit::discrete, 0.0, 5.0, 0.0, ParameterCurve::discrete, 6, clipperStagesChoiceValues, false},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 100.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Saturator parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 10> saturatorTapeParameters {{
    {"drive_db", "Drive", ParameterUnit::db, -12.0, 12.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"tilt", "Tilt", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"shape", "Shape", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"flutter", "Flutter", ParameterUnit::percent, 0.0, 100.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"flutter_speed", "Flutter Speed", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"bias", "Bias", ParameterUnit::percent, -100.0, 100.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"head_bump", "Head Bump", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"head_bump_hz", "Head Bump Frequency", ParameterUnit::hz, 25.0, 200.0, 68.75, ParameterCurve::log2, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 100.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Saturator parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 3> saturatorDriveParameters {{
    {"drive", "Drive", ParameterUnit::percent, 0.0, 100.0, 30.0, ParameterCurve::linear, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 100.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Saturator Stages in label order.
inline constexpr std::array<double, 9> saturatorWavefoldStagesChoiceValues {{0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0}};
/// Saturator parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 5> saturatorWavefoldParameters {{
    {"drive_db", "Drive", ParameterUnit::db, 0.0, 20.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"stages", "Stages", ParameterUnit::discrete, 0.0, 8.0, 0.0, ParameterCurve::discrete, 9, saturatorWavefoldStagesChoiceValues, false},
    {"threshold", "Threshold", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 100.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Bitcrusher parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 4> bitcrusherParameters {{
    {"rate_hz", "Rate", ParameterUnit::hz, 50.0, 44100.0, 44100.0, ParameterCurve::log2, 0, {}, true},
    {"bits", "Bits", ParameterUnit::bits, 1.0, 16.0, 16.0, ParameterCurve::linear, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 100.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Reverb parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 6> reverbPlateParameters {{
    {"pre_delay_ms", "Pre-Delay", ParameterUnit::ms, 0.0, 250.0, 15.0, ParameterCurve::linear, 0, {}, true},
    {"decay", "Decay", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"hp_hz", "HPF", ParameterUnit::hz, 20.0, 2000.0, 120.0, ParameterCurve::log2, 0, {}, true},
    {"lp_hz", "LPF", ParameterUnit::hz, 500.0, 20000.0, 8000.0, ParameterCurve::log2, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 25.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Room Reverb parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 9> reverbRoomParameters {{
    {"pre_delay_ms", "Pre-Delay", ParameterUnit::ms, 0.0, 250.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"decay", "Decay", ParameterUnit::percent, 0.0, 100.0, 30.0, ParameterCurve::linear, 0, {}, true},
    {"damping", "Damping", ParameterUnit::percent, 0.0, 100.0, 40.0, ParameterCurve::linear, 0, {}, true},
    {"distance", "Distance", ParameterUnit::percent, 0.0, 100.0, 40.0, ParameterCurve::linear, 0, {}, false},
    {"early_level", "Early Level", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"hp_hz", "HPF", ParameterUnit::hz, 20.0, 2000.0, 100.0, ParameterCurve::log2, 0, {}, true},
    {"lp_hz", "LPF", ParameterUnit::hz, 500.0, 20000.0, 12000.0, ParameterCurve::log2, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 20.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Reverb parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 11> reverbAmbientParameters {{
    {"pre_delay_ms", "Pre-Delay", ParameterUnit::ms, 0.0, 250.0, 20.0, ParameterCurve::linear, 0, {}, true},
    {"decay", "Decay", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"freeze", "Freeze", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, {}, true},
    {"brightness", "Brightness", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"detune", "Detune", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"lofi", "Lo-Fi", ParameterUnit::percent, 0.0, 100.0, 0.0, ParameterCurve::linear, 0, {}, true},
    {"size", "Size", ParameterUnit::percent, 0.0, 100.0, 80.0, ParameterCurve::linear, 0, {}, true},
    {"hp_hz", "HPF", ParameterUnit::hz, 20.0, 2000.0, 120.0, ParameterCurve::log2, 0, {}, true},
    {"lp_hz", "LPF", ParameterUnit::hz, 500.0, 20000.0, 8000.0, ParameterCurve::log2, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 30.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// Chorus parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 4> chorusParameters {{
    {"rate_hz", "Rate", ParameterUnit::hz, 0.05, 5.0, 0.4, ParameterCurve::log2, 0, {}, true},
    {"depth_ms", "Depth", ParameterUnit::ms, 0.5, 15.0, 3.5, ParameterCurve::log2, 0, {}, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 50.0, ParameterCurve::linear, 0, {}, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, {}, true},
}};

/// One internal effect with its parameter table in projection index order.
struct InternalEffectSpec final {
    InternalEffectType type;
    std::string_view identifier;
    std::string_view displayName;
    bool supportsSidechain = false;
    bool reportsGainReduction = false;
    std::span<const InternalParameterSpec> parameters;
};

inline constexpr std::array<InternalEffectSpec, 21> internalEffectCatalog{{
    {{InternalEffectKind::eq, InternalEffectMode::none}, "eq", "EQ", false, false, eqParameters},
    {{InternalEffectKind::compressor, InternalEffectMode::clean}, "compressor:clean", "Compressor", true, true, compressorCleanParameters},
    {{InternalEffectKind::compressor, InternalEffectMode::character}, "compressor:character", "Compressor", false, true, compressorCharacterParameters},
    {{InternalEffectKind::gate, InternalEffectMode::none}, "gate", "Gate", true, true, gateParameters},
    {{InternalEffectKind::limiter, InternalEffectMode::none}, "limiter", "Limiter", false, true, limiterParameters},
    {{InternalEffectKind::utility, InternalEffectMode::none}, "utility", "Utility", false, false, utilityParameters},
    {{InternalEffectKind::transient_shaper, InternalEffectMode::none}, "transient_shaper", "Transient Shaper", false, false, transientShaperParameters},
    {{InternalEffectKind::filter, InternalEffectMode::none}, "filter", "Filter", false, false, filterParameters},
    {{InternalEffectKind::delay, InternalEffectMode::none}, "delay", "Delay", false, false, delayParameters},
    {{InternalEffectKind::phaser, InternalEffectMode::none}, "phaser", "Phaser", false, false, phaserParameters},
    {{InternalEffectKind::flanger, InternalEffectMode::none}, "flanger", "Flanger", false, false, flangerParameters},
    {{InternalEffectKind::tremolo, InternalEffectMode::none}, "tremolo", "Tremolo", false, false, tremoloParameters},
    {{InternalEffectKind::clipper, InternalEffectMode::none}, "clipper", "Clipper", false, false, clipperParameters},
    {{InternalEffectKind::saturator, InternalEffectMode::tape}, "saturator:tape", "Saturator", false, false, saturatorTapeParameters},
    {{InternalEffectKind::saturator, InternalEffectMode::drive}, "saturator:drive", "Saturator", false, false, saturatorDriveParameters},
    {{InternalEffectKind::saturator, InternalEffectMode::wavefold}, "saturator:wavefold", "Saturator", false, false, saturatorWavefoldParameters},
    {{InternalEffectKind::bitcrusher, InternalEffectMode::none}, "bitcrusher", "Bitcrusher", false, false, bitcrusherParameters},
    {{InternalEffectKind::reverb, InternalEffectMode::plate}, "reverb:plate", "Reverb", false, false, reverbPlateParameters},
    {{InternalEffectKind::reverb, InternalEffectMode::room}, "reverb:room", "Room Reverb", false, false, reverbRoomParameters},
    {{InternalEffectKind::reverb, InternalEffectMode::ambient}, "reverb:ambient", "Reverb", false, false, reverbAmbientParameters},
    {{InternalEffectKind::chorus, InternalEffectMode::none}, "chorus", "Chorus", false, false, chorusParameters},
}};

/// Returns the catalog entry of one effect identity, or `nullptr` when the
/// identity is not registered.
inline const InternalEffectSpec* findInternalEffectSpec(const InternalEffectType& type) noexcept {
    for (const auto& spec : internalEffectCatalog)
        if (spec.type == type) return &spec;
    return nullptr;
}

// clang-format on

}  // namespace riffra::effects
