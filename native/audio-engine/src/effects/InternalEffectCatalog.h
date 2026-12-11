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
enum class InternalEffectKind { eq, compressor, utility };

/// Detection and gain law of the compressor.
enum class CompressorMode { clean };

/// Catalog identity of one internal effect. A mode selects a catalog whose
/// parameters differ from its siblings.
struct InternalEffectType final {
    InternalEffectKind kind = InternalEffectKind::eq;
    CompressorMode mode = CompressorMode::clean;
    bool operator==(const InternalEffectType&) const = default;
};

/// Physical unit of one parameter.
enum class ParameterUnit { hz, db, ms, percent, ratio, q, discrete, boolean };

/// Mapping between a physical value and the 0..=1 automation value.
enum class ParameterCurve { linear, log2, discrete };

/// Contract of one catalog parameter. `defaultValue` is the execution projection
/// value: physical for numbers, 0 or 1 for booleans, and the label index for
/// discrete parameters. Labels are the display contract of riffra-core and are
/// not carried into the engine.
struct InternalParameterSpec final {
    std::string_view id;
    std::string_view name;
    ParameterUnit unit = ParameterUnit::discrete;
    double minimum = 0.0;
    double maximum = 0.0;
    double defaultValue = 0.0;
    ParameterCurve curve = ParameterCurve::linear;
    std::size_t choiceCount = 0;
    bool automatable = false;
};

/// EQ parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 32> eqParameters {{
    {"hpf_enabled", "HPF Enabled", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, false},
    {"hpf_hz", "HPF Frequency", ParameterUnit::hz, 20.0, 1000.0, 80.0, ParameterCurve::log2, 0, true},
    {"hpf_slope", "HPF Slope", ParameterUnit::discrete, 0.0, 1.0, 1.0, ParameterCurve::discrete, 2, false},
    {"lpf_enabled", "LPF Enabled", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, false},
    {"lpf_hz", "LPF Frequency", ParameterUnit::hz, 1000.0, 20000.0, 18000.0, ParameterCurve::log2, 0, true},
    {"lpf_slope", "LPF Slope", ParameterUnit::discrete, 0.0, 1.0, 1.0, ParameterCurve::discrete, 2, false},
    {"band1_enabled", "Band 1 Enabled", ParameterUnit::boolean, 0.0, 1.0, 1.0, ParameterCurve::discrete, 0, true},
    {"band1_type", "Band 1 Type", ParameterUnit::discrete, 0.0, 2.0, 1.0, ParameterCurve::discrete, 3, false},
    {"band1_hz", "Band 1 Frequency", ParameterUnit::hz, 20.0, 20000.0, 100.0, ParameterCurve::log2, 0, true},
    {"band1_gain_db", "Band 1 Gain", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, true},
    {"band1_q", "Band 1 Q", ParameterUnit::q, 0.2, 16.0, 0.71, ParameterCurve::log2, 0, true},
    {"band2_enabled", "Band 2 Enabled", ParameterUnit::boolean, 0.0, 1.0, 1.0, ParameterCurve::discrete, 0, true},
    {"band2_type", "Band 2 Type", ParameterUnit::discrete, 0.0, 2.0, 0.0, ParameterCurve::discrete, 3, false},
    {"band2_hz", "Band 2 Frequency", ParameterUnit::hz, 20.0, 20000.0, 300.0, ParameterCurve::log2, 0, true},
    {"band2_gain_db", "Band 2 Gain", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, true},
    {"band2_q", "Band 2 Q", ParameterUnit::q, 0.2, 16.0, 1.0, ParameterCurve::log2, 0, true},
    {"band3_enabled", "Band 3 Enabled", ParameterUnit::boolean, 0.0, 1.0, 1.0, ParameterCurve::discrete, 0, true},
    {"band3_type", "Band 3 Type", ParameterUnit::discrete, 0.0, 2.0, 0.0, ParameterCurve::discrete, 3, false},
    {"band3_hz", "Band 3 Frequency", ParameterUnit::hz, 20.0, 20000.0, 1000.0, ParameterCurve::log2, 0, true},
    {"band3_gain_db", "Band 3 Gain", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, true},
    {"band3_q", "Band 3 Q", ParameterUnit::q, 0.2, 16.0, 1.0, ParameterCurve::log2, 0, true},
    {"band4_enabled", "Band 4 Enabled", ParameterUnit::boolean, 0.0, 1.0, 1.0, ParameterCurve::discrete, 0, true},
    {"band4_type", "Band 4 Type", ParameterUnit::discrete, 0.0, 2.0, 0.0, ParameterCurve::discrete, 3, false},
    {"band4_hz", "Band 4 Frequency", ParameterUnit::hz, 20.0, 20000.0, 3500.0, ParameterCurve::log2, 0, true},
    {"band4_gain_db", "Band 4 Gain", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, true},
    {"band4_q", "Band 4 Q", ParameterUnit::q, 0.2, 16.0, 1.0, ParameterCurve::log2, 0, true},
    {"band5_enabled", "Band 5 Enabled", ParameterUnit::boolean, 0.0, 1.0, 1.0, ParameterCurve::discrete, 0, true},
    {"band5_type", "Band 5 Type", ParameterUnit::discrete, 0.0, 2.0, 2.0, ParameterCurve::discrete, 3, false},
    {"band5_hz", "Band 5 Frequency", ParameterUnit::hz, 20.0, 20000.0, 10000.0, ParameterCurve::log2, 0, true},
    {"band5_gain_db", "Band 5 Gain", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, true},
    {"band5_q", "Band 5 Q", ParameterUnit::q, 0.2, 16.0, 0.71, ParameterCurve::log2, 0, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, true},
}};

/// Compressor parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 10> compressorCleanParameters {{
    {"detector", "Detector", ParameterUnit::discrete, 0.0, 1.0, 0.0, ParameterCurve::discrete, 2, false},
    {"threshold_db", "Threshold", ParameterUnit::db, -60.0, 0.0, -18.0, ParameterCurve::linear, 0, true},
    {"ratio", "Ratio", ParameterUnit::ratio, 1.0, 20.0, 2.0, ParameterCurve::log2, 0, true},
    {"attack_ms", "Attack", ParameterUnit::ms, 0.1, 200.0, 10.0, ParameterCurve::log2, 0, true},
    {"release_ms", "Release", ParameterUnit::ms, 5.0, 2000.0, 100.0, ParameterCurve::log2, 0, true},
    {"knee_db", "Knee", ParameterUnit::db, 0.0, 24.0, 6.0, ParameterCurve::linear, 0, true},
    {"sc_hpf_hz", "Sidechain HPF", ParameterUnit::hz, 20.0, 500.0, 20.0, ParameterCurve::log2, 0, true},
    {"makeup_db", "Makeup", ParameterUnit::db, -12.0, 24.0, 0.0, ParameterCurve::linear, 0, true},
    {"mix", "Mix", ParameterUnit::percent, 0.0, 100.0, 100.0, ParameterCurve::linear, 0, true},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, true},
}};

/// Utility parameters in projection index order.
inline constexpr std::array<InternalParameterSpec, 7> utilityParameters {{
    {"input_db", "Input", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, true},
    {"width", "Width", ParameterUnit::percent, 0.0, 200.0, 100.0, ParameterCurve::linear, 0, true},
    {"mono_bass_enabled", "Mono Bass", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, false},
    {"mono_below_hz", "Mono Below", ParameterUnit::hz, 20.0, 500.0, 120.0, ParameterCurve::log2, 0, true},
    {"invert_left", "Invert Left", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, false},
    {"invert_right", "Invert Right", ParameterUnit::boolean, 0.0, 1.0, 0.0, ParameterCurve::discrete, 0, false},
    {"output_db", "Output", ParameterUnit::db, -24.0, 24.0, 0.0, ParameterCurve::linear, 0, true},
}};

/// One internal effect with its parameter table in projection index order.
struct InternalEffectSpec final {
    InternalEffectType type;
    std::string_view displayName;
    bool supportsSidechain = false;
    std::span<const InternalParameterSpec> parameters;
};

inline constexpr std::array<InternalEffectSpec, 3> internalEffectCatalog{{
    {{InternalEffectKind::eq, CompressorMode::clean}, "EQ", false, eqParameters},
    {{InternalEffectKind::compressor, CompressorMode::clean}, "Compressor", true, compressorCleanParameters},
    {{InternalEffectKind::utility, CompressorMode::clean}, "Utility", false, utilityParameters},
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
