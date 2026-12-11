#include "InternalEffectRegistry.h"

#include <algorithm>
#include <cmath>

#include "CompressorProcessor.h"
#include "DelayProcessor.h"
#include "EqProcessor.h"
#include "FilterProcessor.h"
#include "FlangerProcessor.h"
#include "PhaserProcessor.h"
#include "TransientShaperProcessor.h"
#include "UtilityProcessor.h"

namespace riffra::effects {
namespace {

[[nodiscard]] InternalEffectType catalogType(const InternalEffectTypeSpec& type) noexcept {
    InternalEffectType result;
    switch (type.kind) {
        case InternalEffectKindSpec::eq:
            result.kind = InternalEffectKind::eq;
            break;
        case InternalEffectKindSpec::compressor:
            result.kind = InternalEffectKind::compressor;
            break;
        case InternalEffectKindSpec::utility:
            result.kind = InternalEffectKind::utility;
            break;
        case InternalEffectKindSpec::transient_shaper:
            result.kind = InternalEffectKind::transient_shaper;
            break;
        case InternalEffectKindSpec::filter:
            result.kind = InternalEffectKind::filter;
            break;
        case InternalEffectKindSpec::delay:
            result.kind = InternalEffectKind::delay;
            break;
        case InternalEffectKindSpec::phaser:
            result.kind = InternalEffectKind::phaser;
            break;
        case InternalEffectKindSpec::flanger:
            result.kind = InternalEffectKind::flanger;
            break;
    }
    result.mode = CompressorMode::clean;
    return result;
}

}  // namespace

const InternalEffectSpec* findProjectedEffectSpec(const InternalEffectTypeSpec& type) noexcept {
    return findInternalEffectSpec(catalogType(type));
}

std::unique_ptr<InternalEffectProcessor> createProcessor(const InternalEffectSpec& spec) {
    switch (spec.type.kind) {
        case InternalEffectKind::eq:
            return std::make_unique<EqProcessor>();
        case InternalEffectKind::compressor:
            return std::make_unique<CompressorProcessor>();
        case InternalEffectKind::utility:
            return std::make_unique<UtilityProcessor>();
        case InternalEffectKind::transient_shaper:
            return std::make_unique<TransientShaperProcessor>();
        case InternalEffectKind::filter:
            return std::make_unique<FilterProcessor>();
        case InternalEffectKind::delay:
            return std::make_unique<DelayProcessor>();
        case InternalEffectKind::phaser:
            return std::make_unique<PhaserProcessor>();
        case InternalEffectKind::flanger:
            return std::make_unique<FlangerProcessor>();
    }
    return nullptr;
}

double normalizeParameter(const InternalParameterSpec& spec, const double physical) noexcept {
    const auto clamped = std::clamp(physical, spec.minimum, spec.maximum);
    switch (spec.curve) {
        case ParameterCurve::linear:
            if (spec.maximum <= spec.minimum) return 0.0;
            return (clamped - spec.minimum) / (spec.maximum - spec.minimum);
        case ParameterCurve::discrete: {
            const auto choices = std::max<std::size_t>(spec.choiceCount, 2);
            const auto slots = static_cast<double>(choices - 1);
            return std::clamp(clamped / slots, 0.0, 1.0);
        }
        case ParameterCurve::log2: {
            if (spec.minimum <= 0.0 || spec.maximum <= spec.minimum) return 0.0;
            return std::clamp(
                std::log2(clamped / spec.minimum) / std::log2(spec.maximum / spec.minimum), 0.0,
                1.0);
        }
    }
    return 0.0;
}

double denormalizeParameter(const InternalParameterSpec& spec, const double normalized) noexcept {
    const auto amount = std::clamp(normalized, 0.0, 1.0);
    switch (spec.curve) {
        case ParameterCurve::linear:
            return spec.minimum + amount * (spec.maximum - spec.minimum);
        case ParameterCurve::discrete: {
            const auto choices = std::max<std::size_t>(spec.choiceCount, 2);
            return std::round(amount * static_cast<double>(choices - 1));
        }
        case ParameterCurve::log2:
            if (spec.minimum <= 0.0 || spec.maximum <= spec.minimum) return spec.minimum;
            return spec.minimum * std::exp2(amount * std::log2(spec.maximum / spec.minimum));
    }
    return spec.minimum;
}

}  // namespace riffra::effects
