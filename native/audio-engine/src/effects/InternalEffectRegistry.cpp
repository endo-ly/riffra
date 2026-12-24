#include "InternalEffectRegistry.h"

#include <algorithm>
#include <cmath>

#include "CompressorProcessor.h"
#include "DelayProcessor.h"
#include "EqProcessor.h"
#include "FilterProcessor.h"
#include "FlangerProcessor.h"
#include "GateProcessor.h"
#include "LimiterProcessor.h"
#include "PhaserProcessor.h"
#include "TransientShaperProcessor.h"
#include "TremoloProcessor.h"
#include "UtilityProcessor.h"
#include "airwindows/AmbientReverbProcessor.h"
#include "airwindows/BitcrusherProcessor.h"
#include "airwindows/CharacterCompressorProcessor.h"
#include "airwindows/ChorusProcessor.h"
#include "airwindows/ClipperProcessor.h"
#include "airwindows/DriveSaturatorProcessor.h"
#include "airwindows/PlateReverbProcessor.h"
#include "airwindows/RoomReverbProcessor.h"
#include "airwindows/TapeSaturatorProcessor.h"
#include "airwindows/WavefoldSaturatorProcessor.h"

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
        case InternalEffectKindSpec::gate:
            result.kind = InternalEffectKind::gate;
            break;
        case InternalEffectKindSpec::limiter:
            result.kind = InternalEffectKind::limiter;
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
        case InternalEffectKindSpec::tremolo:
            result.kind = InternalEffectKind::tremolo;
            break;
        case InternalEffectKindSpec::clipper:
            result.kind = InternalEffectKind::clipper;
            break;
        case InternalEffectKindSpec::saturator:
            result.kind = InternalEffectKind::saturator;
            break;
        case InternalEffectKindSpec::bitcrusher:
            result.kind = InternalEffectKind::bitcrusher;
            break;
        case InternalEffectKindSpec::reverb:
            result.kind = InternalEffectKind::reverb;
            break;
        case InternalEffectKindSpec::chorus:
            result.kind = InternalEffectKind::chorus;
            break;
    }
    switch (type.mode) {
        case InternalEffectModeSpec::none:
            result.mode = InternalEffectMode::none;
            break;
        case InternalEffectModeSpec::clean:
            result.mode = InternalEffectMode::clean;
            break;
        case InternalEffectModeSpec::character:
            result.mode = InternalEffectMode::character;
            break;
        case InternalEffectModeSpec::tape:
            result.mode = InternalEffectMode::tape;
            break;
        case InternalEffectModeSpec::drive:
            result.mode = InternalEffectMode::drive;
            break;
        case InternalEffectModeSpec::wavefold:
            result.mode = InternalEffectMode::wavefold;
            break;
        case InternalEffectModeSpec::plate:
            result.mode = InternalEffectMode::plate;
            break;
        case InternalEffectModeSpec::room:
            result.mode = InternalEffectMode::room;
            break;
        case InternalEffectModeSpec::ambient:
            result.mode = InternalEffectMode::ambient;
            break;
    }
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
            switch (spec.type.mode) {
                case InternalEffectMode::clean:
                    return std::make_unique<CompressorProcessor>();
                case InternalEffectMode::character:
                    return std::make_unique<CharacterCompressorProcessor>();
                default:
                    break;
            }
            break;
        case InternalEffectKind::gate:
            return std::make_unique<GateProcessor>();
        case InternalEffectKind::limiter:
            return std::make_unique<LimiterProcessor>();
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
        case InternalEffectKind::tremolo:
            return std::make_unique<TremoloProcessor>();
        case InternalEffectKind::clipper:
            return std::make_unique<ClipperProcessor>();
        case InternalEffectKind::saturator:
            switch (spec.type.mode) {
                case InternalEffectMode::tape:
                    return std::make_unique<TapeSaturatorProcessor>();
                case InternalEffectMode::drive:
                    return std::make_unique<DriveSaturatorProcessor>();
                case InternalEffectMode::wavefold:
                    return std::make_unique<WavefoldSaturatorProcessor>();
                default:
                    break;
            }
            break;
        case InternalEffectKind::bitcrusher:
            return std::make_unique<BitcrusherProcessor>();
        case InternalEffectKind::reverb:
            switch (spec.type.mode) {
                case InternalEffectMode::plate:
                    return std::make_unique<PlateReverbProcessor>();
                case InternalEffectMode::room:
                    return std::make_unique<RoomReverbProcessor>();
                case InternalEffectMode::ambient:
                    return std::make_unique<AmbientReverbProcessor>();
                default:
                    break;
            }
            break;
        case InternalEffectKind::chorus:
            return std::make_unique<ChorusProcessor>();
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
