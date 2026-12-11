#pragma once

#include <memory>
#include <optional>

#include "InternalEffectProcessor.h"
#include "contract/ExecutionGraph.h"

namespace riffra::effects {

/// Catalog identity of one projected native effect, or `nullptr` when the
/// projection names an effect this engine does not implement.
[[nodiscard]] const InternalEffectSpec* findProjectedEffectSpec(
    const InternalEffectTypeSpec& type) noexcept;

/// Creates the processor of one projected native effect identity.
[[nodiscard]] std::unique_ptr<InternalEffectProcessor> createProcessor(
    const InternalEffectSpec& spec);

/// Converts a projected physical value into the normalized automation value.
[[nodiscard]] double normalizeParameter(const InternalParameterSpec& spec,
                                        double physical) noexcept;

/// Converts a normalized automation value into the projected physical value.
[[nodiscard]] double denormalizeParameter(const InternalParameterSpec& spec,
                                          double normalized) noexcept;

}  // namespace riffra::effects
